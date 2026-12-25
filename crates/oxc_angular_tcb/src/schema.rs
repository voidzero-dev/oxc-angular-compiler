//! Ported from `@angular/compiler`, `src/typecheck/schema.ts`.

use oxc_angular_binder::dom_element_schema::SchemaMetadata;
use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_compiler::ast::r3::R3HostElement;

use crate::api::TypeCheckId;

/// Checks every non-Angular element/property processed in a template and potentially produces
/// diagnostics related to improper usage.
///
/// A `DomSchemaChecker`'s job is to check DOM nodes and their attributes written used in templates
/// and produce diagnostics if the nodes don't conform to the DOM specification. It acts as a
/// collector for these diagnostics.
///
/// Its implementation, `RegistryDomSchemaChecker` of `compiler-cli/src/ngtsc/typecheck/src/dom.ts`,
/// asks `oxc_angular_binder::dom_element_schema`. The spans are ngtsc's already.
pub trait DomSchemaChecker {
    /// Check a non-Angular element and record any diagnostics about it.
    ///
    /// * `tag_name` - Tag name of the element in question.
    /// * `source_span_for_diagnostics` - Span that should be used when reporting diagnostics.
    /// * `schemas` - any active schemas for the template, which might affect the validity of the
    ///   element.
    /// * `host_is_standalone` - Indicates whether the element's host is a standalone component.
    fn check_element(
        &mut self,
        id: TypeCheckId<'_>,
        tag_name: &str,
        source_span_for_diagnostics: SourceRange,
        schemas: &[SchemaMetadata],
        host_is_standalone: bool,
    );

    /// Check a property binding on an element and record any diagnostics about it.
    ///
    /// * `tag_name` - tag name of the element.
    /// * `name` - the name of the property being checked.
    /// * `span` - the source span of the binding.
    /// * `schemas` - any active schemas for the template, which might affect the validity of the
    ///   property.
    fn check_template_element_property(
        &mut self,
        id: TypeCheckId<'_>,
        tag_name: &str,
        name: &str,
        span: SourceRange,
        schemas: &[SchemaMetadata],
        host_is_standalone: bool,
    );

    /// Check an event binding on an element that wasn't claimed by any directive's output and
    /// record any diagnostics about it.
    ///
    /// * `tag_name` - tag name of the element.
    /// * `event_name` - the name of the event being checked.
    /// * `span` - the source span of the event binding's key.
    /// * `schemas` - any active schemas for the template, which might affect the validity of the
    ///   event.
    /// * `has_component` - whether an Angular component matched on the element. Elements with a
    ///   matched component are checked even in the presence of `CUSTOM_ELEMENTS_SCHEMA`, since they
    ///   aren't custom elements.
    fn check_template_element_event(
        &mut self,
        id: TypeCheckId<'_>,
        tag_name: &str,
        event_name: &str,
        span: SourceRange,
        schemas: &[SchemaMetadata],
        has_component: bool,
    );

    /// Check a property binding on a host element and record any diagnostics about it.
    ///
    /// * `element` - the element node in question.
    /// * `name` - the name of the property being checked.
    /// * `span` - the source span of the binding.
    /// * `schemas` - any active schemas for the template, which might affect the validity of the
    ///   property.
    fn check_host_element_property(
        &mut self,
        id: TypeCheckId<'_>,
        element: &R3HostElement<'_>,
        name: &str,
        span: SourceRange,
        schemas: &[SchemaMetadata],
    );
}
