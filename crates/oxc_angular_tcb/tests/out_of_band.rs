//! Writes the calls of the two recorders down, in the form that `record.cjs` gives them.

use oxc_angular_binder::dom_element_schema::SchemaMetadata;
use oxc_angular_binder::offsets::{OffsetMap, SourceRange};
use oxc_angular_binder::t2_api::{
    BindingKind, BindingNode, DirectiveOwner, ElementOrTemplate, ElementTrigger, TemplateEntity,
};
use oxc_angular_compiler::ast::expression::{AbsoluteSourceSpan, BindingPipe, PropertyRead};
use oxc_angular_compiler::ast::r3::{
    R3BoundAttribute, R3BoundEvent, R3Directive, R3Element, R3ForLoopBlock, R3HostElement,
    R3LetDeclaration, R3Reference, R3Variable,
};
use oxc_angular_tcb::api::{TcbDirectiveMetadata, TypeCheckId};
use oxc_angular_tcb::oob::{
    ControlFlowNode, NamedDependencyNode, OutOfBandDiagnosticCategory, OutOfBandDiagnosticRecorder,
    TwoWayBindingConsumer,
};
use oxc_angular_tcb::schema::DomSchemaChecker;
use oxc_str::Ident;
use serde_json::{Value, json};

use crate::environment::ConvertedDirective;
use crate::support::describe::{self, Printer};

/// The name of a schema in the golden files.
pub fn schema_name(schema: SchemaMetadata) -> &'static str {
    match schema {
        SchemaMetadata::CustomElements => "custom-elements",
        SchemaMetadata::NoErrors => "no-errors-schema",
    }
}

fn schema_names(schemas: &[SchemaMetadata]) -> Vec<&'static str> {
    schemas.iter().copied().map(schema_name).collect()
}

/// The calls of the schema checker.
pub struct SchemaCalls<'t> {
    pub calls: Vec<Value>,
    /// The offsets of the file with the class.
    pub host_offsets: &'t OffsetMap,
}

impl DomSchemaChecker for SchemaCalls<'_> {
    fn check_element(
        &mut self,
        _: TypeCheckId<'_>,
        tag_name: &str,
        source_span_for_diagnostics: SourceRange,
        schemas: &[SchemaMetadata],
        host_is_standalone: bool,
    ) {
        let span = describe::range(source_span_for_diagnostics);
        let schemas = schema_names(schemas);
        self.calls.push(json!(["checkElement", tag_name, span, schemas, host_is_standalone]));
    }

    fn check_template_element_property(
        &mut self,
        _: TypeCheckId<'_>,
        tag_name: &str,
        name: &str,
        span: SourceRange,
        schemas: &[SchemaMetadata],
        host_is_standalone: bool,
    ) {
        let (span, schemas) = (describe::range(span), schema_names(schemas));
        let method = "checkTemplateElementProperty";
        self.calls.push(json!([method, tag_name, name, span, schemas, host_is_standalone]));
    }

    fn check_template_element_event(
        &mut self,
        _: TypeCheckId<'_>,
        tag_name: &str,
        event_name: &str,
        span: SourceRange,
        schemas: &[SchemaMetadata],
        has_component: bool,
    ) {
        let (span, schemas) = (describe::range(span), schema_names(schemas));
        let method = "checkTemplateElementEvent";
        self.calls.push(json!([method, tag_name, event_name, span, schemas, has_component]));
    }

    fn check_host_element_property(
        &mut self,
        _: TypeCheckId<'_>,
        element: &R3HostElement<'_>,
        name: &str,
        span: SourceRange,
        schemas: &[SchemaMetadata],
    ) {
        let (span, schemas) = (describe::range(span), schema_names(schemas));
        let tag_names: Vec<_> = element.tag_names.iter().map(Ident::as_str).collect();
        let source_span = describe::range(self.host_offsets.span(element.source_span));
        let element = format!("HostElement({})@{source_span}", tag_names.join(","));
        self.calls.push(json!(["checkHostElementProperty", element, name, span, schemas]));
    }
}

/// The calls of the out-of-band recorder.
pub struct OutOfBandCalls<'t> {
    pub calls: Vec<Value>,
    /// Names the nodes of the template.
    pub printer: Printer<'t>,
    /// The directives of the bound target, by their id.
    pub directives: &'t [ConvertedDirective<'t>],
}

impl OutOfBandCalls<'_> {
    fn directive(&self, directive: &TcbDirectiveMetadata<'_>) -> &str {
        &self.directives[directive.id.0 as usize].name
    }

    fn control_flow_node(&self, node: ControlFlowNode<'_, '_>) -> String {
        self.printer.scoped_node(match node {
            ControlFlowNode::IfBlockBranch(node) => node.into(),
            ControlFlowNode::SwitchBlockCaseGroup(node) => node.into(),
            ControlFlowNode::ForLoopBlock(node) => node.into(),
            ControlFlowNode::ForLoopBlockEmpty(node) => node.into(),
            ControlFlowNode::BoundaryBlock(node) => node.into(),
        })
    }

    fn named_dependency(&self, node: NamedDependencyNode<'_, '_>) -> String {
        self.printer.owner(match node {
            NamedDependencyNode::Component(node) => node.into(),
            NamedDependencyNode::Directive(node) => node.into(),
        })
    }
}

impl OutOfBandDiagnosticRecorder for OutOfBandCalls<'_> {
    fn missing_reference_target(&mut self, _: TypeCheckId<'_>, reference: &R3Reference<'_>) {
        let reference = self.printer.entity(reference.into());
        self.calls.push(json!(["missingReferenceTarget", reference]));
    }

    fn missing_pipe(
        &mut self,
        _: TypeCheckId<'_>,
        ast: &BindingPipe<'_>,
        offsets: &OffsetMap,
        is_standalone: bool,
    ) {
        let pipe = Printer { offsets }.pipe_name(ast);
        self.calls.push(json!(["missingPipe", pipe, is_standalone]));
    }

    fn deferred_pipe_used_eagerly(
        &mut self,
        _: TypeCheckId<'_>,
        ast: &BindingPipe<'_>,
        offsets: &OffsetMap,
        current_block_name: Option<&str>,
        declared_blocks: Option<&[&str]>,
    ) {
        let pipe = Printer { offsets }.pipe_name(ast);
        let method = "deferredPipeUsedEagerly";
        self.calls.push(json!([method, pipe, current_block_name, declared_blocks]));
    }

    fn deferred_component_used_eagerly(
        &mut self,
        _: TypeCheckId<'_>,
        element: ElementOrTemplate<'_, '_>,
        dir_meta: &TcbDirectiveMetadata<'_>,
        current_block_name: Option<&str>,
        declared_blocks: Option<&[&str]>,
    ) {
        let element = self.printer.owner(element.into());
        let directive = self.directive(dir_meta).to_string();
        let method = "deferredComponentUsedEagerly";
        self.calls.push(json!([method, element, directive, current_block_name, declared_blocks]));
    }

    fn duplicate_template_var(
        &mut self,
        _: TypeCheckId<'_>,
        variable: &R3Variable<'_>,
        first_decl: &R3Variable<'_>,
    ) {
        let [variable, first] = [variable, first_decl].map(|node| self.printer.entity(node.into()));
        self.calls.push(json!(["duplicateTemplateVar", variable, first]));
    }

    fn suboptimal_type_inference(&mut self, _: TypeCheckId<'_>, variables: &[&R3Variable<'_>]) {
        let variables = variables.iter().map(|&node| self.printer.entity(node.into()));
        let variables = variables.collect::<Vec<_>>();
        self.calls.push(json!(["suboptimalTypeInference", variables]));
    }

    fn split_two_way_binding(
        &mut self,
        _: TypeCheckId<'_>,
        input: &R3BoundAttribute<'_>,
        output: &R3BoundEvent<'_>,
        input_consumer: &TcbDirectiveMetadata<'_>,
        output_consumer: TwoWayBindingConsumer<'_, '_, '_>,
    ) {
        let input = self.printer.binding(input.into(), false);
        let output = self.printer.binding(output.into(), false);
        let input_consumer = self.directive(input_consumer).to_string();
        let output_consumer = match output_consumer {
            TwoWayBindingConsumer::Directive(directive) => self.directive(directive).to_string(),
            TwoWayBindingConsumer::Element(node) => self.printer.owner(node.into()),
        };
        let method = "splitTwoWayBinding";
        self.calls.push(json!([method, input, output, input_consumer, output_consumer]));
    }

    fn missing_required_inputs(
        &mut self,
        _: TypeCheckId<'_>,
        element: DirectiveOwner<'_, '_>,
        directive_name: &str,
        is_component: bool,
        input_aliases: &[&str],
    ) {
        let element = self.printer.owner(element);
        let method = "missingRequiredInputs";
        self.calls.push(json!([method, element, directive_name, is_component, input_aliases]));
    }

    fn illegal_for_loop_track_access(
        &mut self,
        _: TypeCheckId<'_>,
        block: &R3ForLoopBlock<'_>,
        access: &PropertyRead<'_>,
    ) {
        let block = self.printer.scoped_node(block.into());
        let access = self.printer.property_read_name(access);
        self.calls.push(json!(["illegalForLoopTrackAccess", block, access]));
    }

    fn inaccessible_deferred_trigger_element(
        &mut self,
        _: TypeCheckId<'_>,
        trigger: ElementTrigger<'_, '_>,
    ) {
        let trigger = self.printer.trigger(trigger);
        self.calls.push(json!(["inaccessibleDeferredTriggerElement", trigger]));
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
        self.calls.push(json!([
            "controlFlowPreventingContentProjection",
            category as u8,
            self.printer.owner(projection_node.into()),
            component_name,
            slot_selector,
            self.control_flow_node(control_flow_node),
            preserves_whitespaces,
        ]));
    }

    fn illegal_write_to_let_declaration(
        &mut self,
        _: TypeCheckId<'_>,
        node: &PropertyRead<'_>,
        _: AbsoluteSourceSpan,
        target: &R3LetDeclaration<'_>,
    ) {
        let node = self.printer.property_read_name(node);
        let target = self.printer.entity(target.into());
        self.calls.push(json!(["illegalWriteToLetDeclaration", node, target]));
    }

    fn let_used_before_definition(
        &mut self,
        _: TypeCheckId<'_>,
        node: &PropertyRead<'_>,
        target: &R3LetDeclaration<'_>,
    ) {
        let node = self.printer.property_read_name(node);
        let target = self.printer.entity(target.into());
        self.calls.push(json!(["letUsedBeforeDefinition", node, target]));
    }

    fn conflicting_declaration(&mut self, _: TypeCheckId<'_>, current: &R3LetDeclaration<'_>) {
        let current = self.printer.entity(TemplateEntity::LetDeclaration(current));
        self.calls.push(json!(["conflictingDeclaration", current]));
    }

    fn missing_named_template_dependency(
        &mut self,
        _: TypeCheckId<'_>,
        node: NamedDependencyNode<'_, '_>,
    ) {
        let node = self.named_dependency(node);
        self.calls.push(json!(["missingNamedTemplateDependency", node]));
    }

    fn incorrect_template_dependency_type(
        &mut self,
        _: TypeCheckId<'_>,
        node: NamedDependencyNode<'_, '_>,
    ) {
        let node = self.named_dependency(node);
        self.calls.push(json!(["incorrectTemplateDependencyType", node]));
    }

    fn unclaimed_directive_binding(
        &mut self,
        _: TypeCheckId<'_>,
        directive: &R3Directive<'_>,
        node: BindingNode<'_, '_>,
    ) {
        let directive = self.printer.owner(directive.into());
        let node = self.printer.binding(node, false);
        self.calls.push(json!(["unclaimedDirectiveBinding", directive, node]));
    }

    fn defer_implicit_trigger_missing_placeholder(
        &mut self,
        _: TypeCheckId<'_>,
        trigger: ElementTrigger<'_, '_>,
    ) {
        let trigger = self.printer.trigger(trigger);
        self.calls.push(json!(["deferImplicitTriggerMissingPlaceholder", trigger]));
    }

    fn defer_implicit_trigger_invalid_placeholder(
        &mut self,
        _: TypeCheckId<'_>,
        trigger: ElementTrigger<'_, '_>,
    ) {
        let trigger = self.printer.trigger(trigger);
        self.calls.push(json!(["deferImplicitTriggerInvalidPlaceholder", trigger]));
    }

    fn form_field_unsupported_binding(&mut self, _: TypeCheckId<'_>, node: BindingNode<'_, '_>) {
        let node = self.printer.binding(node, false);
        self.calls.push(json!(["formFieldUnsupportedBinding", node]));
    }

    fn multiple_matching_components(
        &mut self,
        _: TypeCheckId<'_>,
        element: &R3Element<'_>,
        component_names: &[&str],
    ) {
        let element = self.printer.owner(element.into());
        self.calls.push(json!(["multipleMatchingComponents", element, component_names]));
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
        self.calls.push(json!([
            "conflictingHostDirectiveBinding",
            self.printer.owner(node),
            directive_name,
            match kind {
                BindingKind::Input => "input",
                BindingKind::Output => "output",
            },
            class_property_name,
            aliases,
        ]));
    }
}
