//! Ported from `@angular/compiler-cli`, `src/ngtsc/typecheck/src/oob.ts`.

use oxc_angular_binder::changes::{Change, Changes};
use oxc_angular_binder::nodes::NodeKey;
use oxc_angular_binder::offsets::{OffsetMap, SourceRange};
use oxc_angular_binder::t2_api::{
    BindingKind, BindingNode, DirectiveId, DirectiveOwner, ElementOrTemplate, ElementTrigger,
};
use oxc_angular_compiler::ast::expression::{
    AbsoluteSourceSpan, BindingPipe, BindingType, PropertyRead,
};
use oxc_angular_compiler::ast::r3::{
    R3BoundAttribute, R3BoundEvent, R3Directive, R3Element, R3ForLoopBlock, R3LetDeclaration,
    R3Reference, R3Variable,
};
use oxc_angular_project::ids::FileId;
use oxc_span::Span;
use rustc_hash::FxHashSet;

use super::diagnostics::{Category, Diagnostic, ErrorCode, RelatedFile, RelatedMessage, Source};
use super::tcb_adapter::CheckedClass;
use crate::api::{TcbDirectiveMetadata, TypeCheckId};
use crate::oob::{
    ControlFlowNode, NamedDependencyNode, OutOfBandDiagnosticCategory, OutOfBandDiagnosticRecorder,
    TwoWayBindingConsumer,
};

/// The classes of the pipes of `@angular/common`, by their name in a template
/// (`pipeSuggestions`).
const PIPE_SUGGESTIONS: [(&str, &str); 13] = [
    ("async", "AsyncPipe"),
    ("uppercase", "UpperCasePipe"),
    ("lowercase", "LowerCasePipe"),
    ("json", "JsonPipe"),
    ("slice", "SlicePipe"),
    ("number", "DecimalPipe"),
    ("percent", "PercentPipe"),
    ("titlecase", "TitleCasePipe"),
    ("currency", "CurrencyPipe"),
    ("date", "DatePipe"),
    ("i18nPlural", "I18nPluralPipe"),
    ("i18nSelect", "I18nSelectPipe"),
    ("keyvalue", "KeyValuePipe"),
];

/// Makes the diagnostics of one block.
pub struct OutOfBandDiagnosticRecorderImpl<'d, 'c, 't, 'a, 'r> {
    /// Gets them.
    diagnostics: &'d mut Vec<Diagnostic>,
    /// The place of the class in the check file.
    block: u32,
    class: &'c CheckedClass<'t, 'a, 'r>,
    /// Where Angular's documentation is (`DOC_PAGE_BASE_URL`).
    doc_page_base_url: &'d str,
    /// What the version of Angular changed.
    changes: Changes,
    /// Tracks which `BindingPipe` nodes have already been recorded as invalid, so only one
    /// diagnostic is ever produced per node.
    recorded_pipes: FxHashSet<NodeKey>,
}

impl<'d, 'c, 't, 'a, 'r> OutOfBandDiagnosticRecorderImpl<'d, 'c, 't, 'a, 'r> {
    /// A recorder that adds to `diagnostics`.
    pub fn new(
        diagnostics: &'d mut Vec<Diagnostic>,
        block: u32,
        class: &'c CheckedClass<'t, 'a, 'r>,
        doc_page_base_url: &'d str,
        changes: Changes,
    ) -> Self {
        let recorded_pipes = FxHashSet::default();
        Self { diagnostics, block, class, doc_page_base_url, changes, recorded_pipes }
    }

    fn push(&mut self, code: ErrorCode, span: SourceRange, message: String) -> &mut Diagnostic {
        self.diagnostics.push(Diagnostic {
            block: self.block,
            code,
            category: Category::Error,
            message,
            source: Source::Template,
            span,
            related: Vec::new(),
        });
        let last = self.diagnostics.len() - 1;
        &mut self.diagnostics[last]
    }

    fn span(&self, span: Span) -> SourceRange {
        self.class.template_offsets.span(span)
    }

    fn tag_name_span(&self, node: DirectiveOwner<'_, '_>) -> SourceRange {
        // Only highlight the tag name since highlighting the entire start tag can be noisy.
        match node {
            DirectiveOwner::Element(node) => self.name_span(node.start_source_span, &node.name),
            DirectiveOwner::Directive(node) => self.name_span(node.start_source_span, &node.name),
            DirectiveOwner::Component(node) => {
                self.name_span(node.start_source_span, &node.component_name)
            }
            DirectiveOwner::Template(node) => self.span(node.start_source_span),
            DirectiveOwner::HostElement(node) => self.span(node.source_span),
        }
    }

    fn name_span(&self, start_source_span: Span, name: &str) -> SourceRange {
        let start = self.span(start_source_span).start + 1;
        SourceRange { start, end: start + utf16_len(name) }
    }

    /// The message about one half of a two-way binding that goes to a directive. Its file is one of
    /// the program always.
    fn half_of_binding(
        &self,
        half: &str,
        directive: &TcbDirectiveMetadata<'_>,
    ) -> Option<RelatedMessage> {
        let is_directive =
            !directive.is_component && self.changes.has(Change::DirectivesInTwoWayBindings);
        let kind = if is_directive { "directive" } else { "component" };
        Some(RelatedMessage {
            text: format!("The {half} half of the binding is to the '{}' {kind}.", directive.name),
            span: directive.reference.node_name_span?,
            file: Some(RelatedFile::File(self.file_of(directive.id))),
        })
    }

    /// What is wrong with a `@defer` that waits for its placeholder.
    fn misplaced_implicit_trigger(&self, placeholder: &str) -> String {
        let missing =
            if self.changes.has(Change::DeferTriggerOptions) { "target" } else { "parameters" };
        format!(
            "Trigger with no {missing} can only be placed on an @defer that has a @placeholder \
             block{placeholder}"
        )
    }

    fn file_of(&self, directive: DirectiveId) -> FileId {
        let base = self.class.bound_target.base_directive(directive);
        self.class.scope.directives[base.index()].reference.class.file
    }
}

fn utf16_len(text: &str) -> u32 {
    let length = if text.is_ascii() { text.len() } else { text.encode_utf16().count() };
    u32::try_from(length).unwrap_or(u32::MAX)
}

/// `'a', 'b'`
fn quoted_list(names: &[&str], quote: char) -> String {
    let mut out = String::new();
    for name in names {
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push(quote);
        out.push_str(name);
        out.push(quote);
    }
    out
}

/// The block where a deferred dependency is used, and the ones that it is declared for.
fn blocks<'b>(current: Option<&'b str>, declared: Option<&[&str]>) -> Option<(&'b str, String)> {
    let declared = declared.filter(|declared| !declared.is_empty())?;
    Some((current?, declared.join(", ")))
}

impl OutOfBandDiagnosticRecorder for OutOfBandDiagnosticRecorderImpl<'_, '_, '_, '_, '_> {
    fn missing_reference_target(&mut self, _: TypeCheckId<'_>, reference: &R3Reference<'_>) {
        let value = reference.value.trim();
        let message = format!("No directive found with exportAs '{value}'.");
        let span = self.span(reference.value_span.unwrap_or(reference.source_span));
        self.push(ErrorCode::MissingReferenceTarget, span, message);
    }

    fn missing_pipe(
        &mut self,
        _: TypeCheckId<'_>,
        ast: &BindingPipe<'_>,
        offsets: &OffsetMap,
        is_standalone: bool,
    ) {
        if !self.recorded_pipes.insert(NodeKey::of(ast)) {
            return;
        }
        let name = ast.name.as_str();
        let mut message = format!("No pipe found with name '{name}'.");
        let suggestion = PIPE_SUGGESTIONS.iter().find(|(pipe, _)| *pipe == name);
        if let Some((_, class)) = suggestion
            && self.changes.has(Change::PipeSuggestions)
        {
            let owner = if is_standalone { "component" } else { "module declaring the component" };
            let help = format!(
                "\nTo fix this, import the \"{class}\" class from \"@angular/common\" and add it \
                 to the \"imports\" array of the {owner}."
            );
            message.push_str(&help);
        }
        self.push(ErrorCode::MissingPipe, offsets.absolute_span(ast.name_span), message);
    }

    fn deferred_pipe_used_eagerly(
        &mut self,
        _: TypeCheckId<'_>,
        ast: &BindingPipe<'_>,
        offsets: &OffsetMap,
        current_block_name: Option<&str>,
        declared_blocks: Option<&[&str]>,
    ) {
        if !self.recorded_pipes.insert(NodeKey::of(ast)) {
            return;
        }
        let name = ast.name.as_str();
        let imported =
            if self.changes.has(Change::DeferredImportsByBlock) { "imported" } else { "imported " };
        let message = match blocks(current_block_name, declared_blocks) {
            Some((current, declared)) => format!(
                "Pipe '{name}' was imported via `@Component.deferredImports` under block \
                 '{declared}', but is used in a `@defer` block configured for '{current}'. \
                 To fix this, add '{name}' to 'deferredImports.{current}'."
            ),
            None => format!(
                "Pipe '{name}' was {imported} via `@Component.deferredImports`, \
                 but was used outside of a `@defer` block in a template. To fix this, either \
                 use the '{name}' pipe inside of a `@defer` block or import this dependency \
                 using the `@Component.imports` field."
            ),
        };
        let span = offsets.absolute_span(ast.name_span);
        self.push(ErrorCode::DeferredPipeUsedEagerly, span, message);
    }

    fn deferred_component_used_eagerly(
        &mut self,
        _: TypeCheckId<'_>,
        element: ElementOrTemplate<'_, '_>,
        dir_meta: &TcbDirectiveMetadata<'_>,
        current_block_name: Option<&str>,
        declared_blocks: Option<&[&str]>,
    ) {
        let (element_name, start_source_span) = match element {
            ElementOrTemplate::Element(node) => (node.name.as_str(), node.start_source_span),
            ElementOrTemplate::Template(node) => {
                (node.tag_name.as_deref().unwrap_or("ng-template"), node.start_source_span)
            }
        };
        let name = dir_meta.name;
        let (kind, used) =
            if dir_meta.is_component { ("Component", "as") } else { ("Directive", "on") };
        let start = format!(
            "{kind} '{name}' (used {used} element '{element_name}') was imported via \
             `@Component.deferredImports`"
        );
        let message = match blocks(current_block_name, declared_blocks) {
            _ if !self.changes.has(Change::DeferredImportsByBlock) => format!(
                "Element '{element_name}' contains a component or a directive that was imported  \
                 via `@Component.deferredImports`, but the element itself is located outside of a \
                 `@defer` block in a template. To fix this, either use the '{element_name}' \
                 element inside of a `@defer` block or import referenced component/directive \
                 dependency using the `@Component.imports` field."
            ),
            Some((current, declared)) => format!(
                "{start} under block '{declared}', but is used in a `@defer` block configured for \
                 '{current}'. To fix this, add '{name}' to 'deferredImports.{current}'."
            ),
            None => format!(
                "{start}, but was used outside of a `@defer` block in a template. To fix this, \
                 either use the '{element_name}' element inside of a `@defer` block or \
                 import '{name}' using the `@Component.imports` field."
            ),
        };
        let span = self.span(start_source_span);
        self.push(ErrorCode::DeferredDirectiveUsedEagerly, span, message);
    }

    fn duplicate_template_var(
        &mut self,
        _: TypeCheckId<'_>,
        variable: &R3Variable<'_>,
        first_decl: &R3Variable<'_>,
    ) {
        let message = format!(
            "Cannot redeclare variable '{}' as it was previously declared elsewhere for the same \
             template.",
            variable.name
        );
        // The allocation of the error here is pretty useless for variables declared in microsyntax,
        // since the sourceSpan refers to the entire microsyntax property, not a span for the
        // specific variable in question.
        let offsets = self.class.template_offsets;
        let span = offsets.moved_span(variable.source_span);
        let first = RelatedMessage {
            text: format!("The variable '{}' was first declared here.", first_decl.name),
            span: offsets.moved_span(first_decl.source_span),
            file: Some(RelatedFile::Source),
        };
        self.push(ErrorCode::DuplicateVariableDeclaration, span, message).related.push(first);
    }

    fn suboptimal_type_inference(&mut self, _: TypeCheckId<'_>, variables: &[&R3Variable<'_>]) {
        // Select one of the template variables that's most suitable for reporting the diagnostic.
        // Any variable will do, but prefer one bound to the context's $implicit if present.
        let is_implicit =
            |variable: &&&R3Variable<'_>| matches!(variable.value.as_str(), "" | "$implicit");
        let Some(variable) = variables.iter().rfind(is_implicit).or_else(|| variables.first())
        else {
            // There is no variable on which to report the diagnostic.
            return;
        };
        let others = match variables.len() - 1 {
            0 => String::new(),
            1 => " (and 1 other)".to_string(),
            others => format!(" (and {others} others)"),
        };
        let message = format!(
            "This structural directive supports advanced type inference, but the current compiler \
             configuration prevents its usage. The variable '{}'{others} will have type 'any' as a \
             result.\n\nConsider enabling the 'strictTemplates' option in your tsconfig.json for \
             better type inference within this template.",
            variable.name
        );
        let span = self.class.template_offsets.moved_span(variable.key_span);
        self.push(ErrorCode::SuggestSuboptimalTypeInference, span, message).category =
            Category::Suggestion;
    }

    fn split_two_way_binding(
        &mut self,
        _: TypeCheckId<'_>,
        input: &R3BoundAttribute<'_>,
        output: &R3BoundEvent<'_>,
        input_consumer: &TcbDirectiveMetadata<'_>,
        output_consumer: TwoWayBindingConsumer<'_, '_, '_>,
    ) {
        let name = input.name.as_str();
        let guide = if self.changes.has(Change::NextDocumentation) {
            format!("{}/guide/templates/two-way-binding", self.doc_page_base_url)
        } else {
            "https://angular.dev/guide/templates/two-way-binding#how-two-way-binding-works"
                .to_string()
        };
        let message = format!(
            "The property and event halves of the two-way binding '{name}' are not bound to the \
             same target.\n            Find more at {guide}"
        );
        let mut related = Vec::new();
        related.extend(self.half_of_binding("property", input_consumer));
        related.extend(match output_consumer {
            TwoWayBindingConsumer::Directive(directive) => self.half_of_binding("event", directive),
            // A template is never in a declaration file.
            TwoWayBindingConsumer::Element(element) => Some(RelatedMessage {
                text: format!(
                    "The event half of the binding is to a native event called '{name}' on the \
                     <{}> DOM element.\n \n Are you missing an output declaration called '{}'?",
                    element.name, output.name
                ),
                span: self.name_span(element.source_span, &element.name),
                file: None,
            }),
        });
        let span = self.span(input.key_span);
        self.push(ErrorCode::SplitTwoWayBinding, span, message).related = related;
    }

    fn missing_required_inputs(
        &mut self,
        _: TypeCheckId<'_>,
        element: DirectiveOwner<'_, '_>,
        directive_name: &str,
        is_component: bool,
        input_aliases: &[&str],
    ) {
        let message = format!(
            "Required input{} {} from {} {directive_name} must be specified.",
            if input_aliases.len() == 1 { "" } else { "s" },
            quoted_list(input_aliases, '\''),
            if is_component { "component" } else { "directive" },
        );
        let span = match element {
            DirectiveOwner::Element(element)
                if !self.changes.has(Change::TagNamesOfMissingInputs) =>
            {
                self.span(element.start_source_span)
            }
            element => self.tag_name_span(element),
        };
        self.push(ErrorCode::MissingRequiredInputs, span, message);
    }

    fn illegal_for_loop_track_access(
        &mut self,
        _: TypeCheckId<'_>,
        block: &R3ForLoopBlock<'_>,
        access: &PropertyRead<'_>,
    ) {
        let index = block.context_variables.iter().filter(|variable| variable.value == "$index");
        let variables = std::iter::once(&block.item).chain(index);
        let variables: Vec<_> = variables.map(|variable| variable.name.as_str()).collect();
        let message = format!(
            "Cannot access '{}' inside of a track expression. Only {} and properties on the \
             containing component are available to this expression.",
            access.name,
            quoted_list(&variables, '\'')
        );
        let span = self.class.template_offsets.absolute_span(access.source_span);
        self.push(ErrorCode::IllegalForLoopTrackAccess, span, message);
    }

    fn inaccessible_deferred_trigger_element(
        &mut self,
        _: TypeCheckId<'_>,
        trigger: ElementTrigger<'_, '_>,
    ) {
        let message = match trigger.reference() {
            None => "Trigger cannot find reference. Make sure that the @defer block has a \
                     @placeholder with at least one root element node."
                .to_string(),
            Some(reference) => format!(
                "Trigger cannot find reference \"{reference}\".\nCheck that an element with \
                 #{reference} exists in the same template and it's accessible from the @defer \
                 block.\nDeferred blocks can only access triggers in same view, a parent embedded \
                 view or the root view of the @placeholder block."
            ),
        };
        let span = self.span(trigger.source_span());
        self.push(ErrorCode::InaccessibleDeferredTriggerElement, span, message);
    }

    fn control_flow_preventing_content_projection(
        &mut self,
        _: TypeCheckId<'_>,
        category: OutOfBandDiagnosticCategory,
        projection_node: ElementOrTemplate<'_, '_>,
        component_name: &str,
        slot_selector: &str,
        control_flow_node: ControlFlowNode<'_, '_>,
        preserves_whitespaces: bool,
    ) {
        let name_span = match control_flow_node {
            ControlFlowNode::IfBlockBranch(node) => node.name_span,
            ControlFlowNode::SwitchBlockCaseGroup(node) => node.name_span,
            ControlFlowNode::ForLoopBlock(node) => node.name_span,
            ControlFlowNode::ForLoopBlockEmpty(node) => node.name_span,
            ControlFlowNode::BoundaryBlock(node) => node.name_span,
        };
        let name = name_span.start as usize..name_span.end as usize;
        let name = self.class.template_text.get(name).unwrap_or_default().trim();
        let note = if preserves_whitespaces {
            "\nNote: the host component has `preserveWhitespaces: true` which may cause whitespace \
             to affect content projection."
        } else {
            ""
        };
        let (wrap, split) = if self.changes.has(Change::ContentProjectionByAttribute) {
            (
                format!(
                    "<ng-container ngProjectAs=\"{slot_selector}\"> to explicitly target the \
                     \"{slot_selector}\" slot. Use this when all nodes in the block should be \
                     projected into the same slot."
                ),
                " Use this when nodes in the block target different slots.",
            )
        } else {
            (format!("<ng-container/> that matches the \"{slot_selector}\" selector."), "")
        };
        let message = format!(
            "Node matches the \"{slot_selector}\" slot of the \"{component_name}\" component, but \
             will not be projected into the specific slot because the surrounding {name} has more \
             than one node at its root. To project the node in the right slot, you can:\n\n\
             1. Wrap the content of the {name} block in an {wrap}\n\
             2. Split the content of the {name} block across multiple {name} blocks such that each \
             one only has a single projectable node at its root.{split}\n\
             3. Remove all content from the {name} block, except for the node being projected.\
             {note}\n\n\
             This check can be disabled using the \
             `extendedDiagnostics.checks.controlFlowPreventingContentProjection = \"suppress\" \
             compiler option.`"
        );
        let span = self.span(match projection_node {
            ElementOrTemplate::Element(node) => node.start_source_span,
            ElementOrTemplate::Template(node) => node.start_source_span,
        });
        self.push(ErrorCode::ControlFlowPreventingContentProjection, span, message).category =
            match category {
                OutOfBandDiagnosticCategory::Error => Category::Error,
                OutOfBandDiagnosticCategory::Warning => Category::Warning,
            };
    }

    fn illegal_write_to_let_declaration(
        &mut self,
        _: TypeCheckId<'_>,
        node: &PropertyRead<'_>,
        operation: AbsoluteSourceSpan,
        target: &R3LetDeclaration<'_>,
    ) {
        let message = format!("Cannot assign to @let declaration '{}'.", target.name);
        let is_binary = self.changes.has(Change::AssignmentsAsBinary);
        let span = if is_binary { node.source_span } else { operation };
        let span = self.class.template_offsets.absolute_span(span);
        self.push(ErrorCode::IllegalLetWrite, span, message);
    }

    fn let_used_before_definition(
        &mut self,
        _: TypeCheckId<'_>,
        node: &PropertyRead<'_>,
        target: &R3LetDeclaration<'_>,
    ) {
        let message =
            format!("Cannot read @let declaration '{}' before it has been defined.", target.name);
        let span = self.class.template_offsets.absolute_span(node.source_span);
        self.push(ErrorCode::LetUsedBeforeDefinition, span, message);
    }

    fn conflicting_declaration(&mut self, _: TypeCheckId<'_>, decl: &R3LetDeclaration<'_>) {
        let message = format!(
            "Cannot declare @let called '{}' as there is another symbol in the template with the \
             same name.",
            decl.name
        );
        let span = self.span(self.changes.let_declaration_span(decl));
        self.push(ErrorCode::ConflictingLetDeclaration, span, message);
    }

    fn missing_named_template_dependency(
        &mut self,
        _: TypeCheckId<'_>,
        node: NamedDependencyNode<'_, '_>,
    ) {
        let (name, span) = match node {
            NamedDependencyNode::Component(node) => (&node.component_name, node.start_source_span),
            NamedDependencyNode::Directive(node) => (&node.name, node.start_source_span),
        };
        // Wording is meant to mimic the wording TS uses in their diagnostic for missing symbols.
        let message = format!(
            "Cannot find name \"{name}\". Selectorless references are only supported to classes or \
             non-type import statements."
        );
        self.push(ErrorCode::MissingNamedTemplateDependency, self.span(span), message);
    }

    fn incorrect_template_dependency_type(
        &mut self,
        _: TypeCheckId<'_>,
        node: NamedDependencyNode<'_, '_>,
    ) {
        let (kind, span) = match node {
            NamedDependencyNode::Component(node) => ("@Component", node.start_source_span),
            NamedDependencyNode::Directive(node) => ("@Directive", node.start_source_span),
        };
        let message = format!("Incorrect reference type. Type must be a standalone {kind}.");
        self.push(ErrorCode::IncorrectNamedTemplateDependencyType, self.span(span), message);
    }

    fn unclaimed_directive_binding(
        &mut self,
        _: TypeCheckId<'_>,
        directive: &R3Directive<'_>,
        node: BindingNode<'_, '_>,
    ) {
        let (kind, name, span) = match node {
            BindingNode::BoundAttribute(node) => ("input", &node.name, node.key_span),
            BindingNode::TextAttribute(node) => {
                ("input", &node.name, node.key_span.unwrap_or(node.source_span))
            }
            BindingNode::BoundEvent(node) => ("output", &node.name, node.key_span),
        };
        let message = format!(
            "Directive {} does not have an {kind} named \"{name}\". Bindings to directives must \
             target existing inputs or outputs.",
            directive.name
        );
        self.push(ErrorCode::UnclaimedDirectiveBinding, self.span(span), message);
    }

    fn defer_implicit_trigger_missing_placeholder(
        &mut self,
        _: TypeCheckId<'_>,
        trigger: ElementTrigger<'_, '_>,
    ) {
        let message = self.misplaced_implicit_trigger("");
        let span = self.span(trigger.source_span());
        self.push(ErrorCode::DeferImplicitTriggerMissingPlaceholder, span, message);
    }

    fn defer_implicit_trigger_invalid_placeholder(
        &mut self,
        _: TypeCheckId<'_>,
        trigger: ElementTrigger<'_, '_>,
    ) {
        let message = self.misplaced_implicit_trigger(" with exactly one root element node");
        let span = self.span(trigger.source_span());
        self.push(ErrorCode::DeferImplicitTriggerInvalidPlaceholder, span, message);
    }

    fn form_field_unsupported_binding(&mut self, _: TypeCheckId<'_>, node: BindingNode<'_, '_>) {
        let what = match node {
            BindingNode::BoundAttribute(node) => {
                let name = node.name.as_str();
                match node.binding_type {
                    BindingType::Property => format!("Binding to '[{name}]'"),
                    BindingType::Attribute => format!("Binding to '[attr.{name}]'"),
                    BindingType::TwoWay => format!("Binding to '[({name})]'"),
                    // We shouldn't hit this, but we have this logic as a fallback.
                    _ => format!("Binding to '{name}'"),
                }
            }
            BindingNode::TextAttribute(node) => format!("Setting the '{}' attribute", node.name),
            BindingNode::BoundEvent(node) => format!("Setting the '{}' attribute", node.name),
        };
        let input = if self.changes.has(Change::NoFieldDirective) { "formField" } else { "field" };
        let message = format!("{what} is not allowed on nodes using the '[{input}]' directive");
        let span = self.span(node.source_span());
        self.push(ErrorCode::FormFieldUnsupportedBinding, span, message);
    }

    fn multiple_matching_components(
        &mut self,
        _: TypeCheckId<'_>,
        element: &R3Element<'_>,
        component_names: &[&str],
    ) {
        let message = format!(
            "Multiple components match node with tagname {}: {}.",
            element.name,
            quoted_list(component_names, '\'')
        );
        let span = self.name_span(element.start_source_span, &element.name);
        self.push(ErrorCode::MultipleMatchingComponents, span, message);
    }

    fn conflicting_host_directive_binding(
        &mut self,
        _: TypeCheckId<'_>,
        node: DirectiveOwner<'_, '_>,
        directive_name: &str,
        kind: BindingKind,
        class_property_name: &str,
        aliases: &[&str],
    ) {
        let (declared, kind) = match kind {
            BindingKind::Input => ("Input", "input"),
            BindingKind::Output => ("Output", "output"),
        };
        let message = format!(
            "{declared} declared in {directive_name}.{class_property_name} is exposed under the \
             following conflicting names: {}. An {kind} can only be exposed under a single name.",
            quoted_list(aliases, '"')
        );
        let span = self.tag_name_span(node);
        // The code is negative, as it has a guide.
        let code = if self.changes.has(Change::GuideLinks) {
            ErrorCode::ConflictingHostDirectiveBinding
        } else {
            ErrorCode::None
        };
        self.push(code, span, message);
    }
}
