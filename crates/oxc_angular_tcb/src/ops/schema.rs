//! Ported from `@angular/compiler`, `src/typecheck/ops/schema.ts`.

use oxc_angular_binder::dom_element_schema::DomElementSchemaRegistry;
use oxc_angular_compiler::ast::expression::BindingType;
use oxc_angular_compiler::ast::r3::{R3Component, R3Element, R3HostElement, R3Template};

use super::base::TcbOp;
use super::bindings::Claimed;
use super::codegen::TcbIdentifier;
use super::context::Context;
use super::scope::Scope;
use super::selectorless::get_component_tag_name;

/// An element that is checked against the DOM schema.
#[derive(Clone, Copy)]
pub(crate) enum SchemaElement<'t, 'a> {
    /// An element of the template.
    Element(&'t R3Element<'a>),
    /// A component of a selectorless template, which can have a tag name.
    Component(&'t R3Component<'a>),
    /// An explicit `<ng-template>`.
    NgTemplate(&'t R3Template<'a>),
    /// The host element of a directive.
    HostElement(&'t R3HostElement<'a>),
}

/// A `TcbOp` which feeds elements and unclaimed properties to the `DomSchemaChecker`.
///
/// The DOM schema is not checked via TCB code generation. Instead, the `DomSchemaChecker` ingests
/// elements and property bindings and accumulates synthetic `ts.Diagnostic`s out-of-band. These are
/// later merged with the diagnostics generated from the TCB.
///
/// For convenience, the TCB iteration of the template is used to drive the `DomSchemaChecker` via
/// the `TcbDomSchemaCheckerOp`.
pub(crate) struct TcbDomSchemaCheckerOp<'t, 'a> {
    pub(crate) element: SchemaElement<'t, 'a>,
    pub(crate) check_element: bool,
    pub(crate) claimed: Claimed<'t>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbDomSchemaCheckerOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, _scope: Scope) -> Option<TcbIdentifier> {
        // The name and the start tag of an element of the template.
        let (template_element, bindings) = match self.element {
            SchemaElement::Element(element) => {
                (Some((element.name.as_str(), element.start_source_span)), &element.inputs)
            }
            SchemaElement::Component(component) => {
                let tag_name = get_component_tag_name(component);
                (Some((tag_name, component.start_source_span)), &component.inputs)
            }
            // Its name has no namespace.
            SchemaElement::NgTemplate(template) => {
                (Some(("ng-template", template.start_source_span)), &template.inputs)
            }
            SchemaElement::HostElement(element) => (None, &element.bindings),
        };

        if let Some((tag_name, start_source_span)) = template_element
            && self.check_element
        {
            tcb.dom_schema_checker.check_element(
                tcb.id,
                tag_name,
                tcb.offsets.span(start_source_span),
                tcb.schemas,
                tcb.host_is_standalone,
            );
        }

        let registry = DomElementSchemaRegistry::new(tcb.config.changes);
        for binding in bindings {
            if !matches!(binding.binding_type, BindingType::Property | BindingType::TwoWay)
                || matches!(binding.name.as_str(), "style" | "class")
            {
                continue;
            }
            let is_claimed = self.claimed.has_input(&binding.name)
                || matches!(self.element, SchemaElement::NgTemplate(_))
                    && self.claimed.has_selector_attribute(&binding.name);
            if is_claimed {
                // Skip this binding as it was claimed by a directive.
                continue;
            }

            // A direct binding to a property.
            let property_name = registry.get_mapped_prop_name(&binding.name);
            if let Some((tag_name, _)) = template_element {
                tcb.dom_schema_checker.check_template_element_property(
                    tcb.id,
                    tag_name,
                    property_name,
                    tcb.offsets.span(binding.source_span),
                    tcb.schemas,
                    tcb.host_is_standalone,
                );
            } else if let SchemaElement::HostElement(element) = self.element {
                tcb.dom_schema_checker.check_host_element_property(
                    tcb.id,
                    element,
                    property_name,
                    tcb.offsets.span(binding.key_span),
                    tcb.schemas,
                );
            }
        }
        None
    }
}
