//! Ported from `@angular/compiler-cli`, `src/ngtsc/typecheck/src/dom.ts`.

use oxc_angular_binder::changes::{Change, Changes};
use oxc_angular_binder::dom_element_schema::{DomElementSchemaRegistry, SchemaMetadata};
use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_compiler::ast::r3::R3HostElement;
use oxc_angular_compiler::parser::html::split_ns_name;

use super::diagnostics::{Category, Diagnostic, ErrorCode, Source};
use crate::api::TypeCheckId;
use crate::schema::DomSchemaChecker;

/// Checks non-Angular elements and properties against the `DomElementSchemaRegistry`, a schema
/// maintained by the Angular team via extraction from a browser IDL.
pub struct RegistryDomSchemaChecker<'d> {
    /// Gets the diagnostics.
    pub diagnostics: &'d mut Vec<Diagnostic>,
    /// The place of the class in the check file.
    pub block: u32,
    /// What the version of Angular changed.
    pub changes: Changes,
}

impl RegistryDomSchemaChecker<'_> {
    fn registry(&self) -> DomElementSchemaRegistry {
        DomElementSchemaRegistry::new(self.changes)
    }

    fn push(&mut self, code: ErrorCode, source: Source, span: SourceRange, message: String) {
        self.diagnostics.push(Diagnostic {
            block: self.block,
            code,
            category: Category::Error,
            message,
            source,
            span,
            related: Vec::new(),
        });
    }
}

/// Native DOM events are almost all lowercase and custom events conventionally use
/// dash-separated names, so only names that look like misspelled directive outputs (single
/// camelCase identifiers) are candidates for the check of events.
fn is_unclaimed_event_candidate(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'$' | b'_'))
        && name.bytes().any(|byte| byte.is_ascii_uppercase())
}

fn decorator(host_is_standalone: bool) -> &'static str {
    if host_is_standalone { "@Component" } else { "@NgModule" }
}

fn where_to_import(host_is_standalone: bool) -> &'static str {
    if host_is_standalone {
        "included in the '@Component.imports' of this component"
    } else {
        "part of this module"
    }
}

impl DomSchemaChecker for RegistryDomSchemaChecker<'_> {
    fn check_element(
        &mut self,
        _: TypeCheckId<'_>,
        tag_name: &str,
        source_span_for_diagnostics: SourceRange,
        schemas: &[SchemaMetadata],
        host_is_standalone: bool,
    ) {
        // HTML elements inside an SVG `foreignObject` are declared in the `xhtml` namespace.
        // We need to strip it before handing it over to the registry because all HTML tag names
        // in the registry are without a namespace.
        let name = tag_name.strip_prefix(":xhtml:").unwrap_or(tag_name);
        if self.registry().has_element(name, schemas) {
            return;
        }
        let schemas = format!("'{}.schemas'", decorator(host_is_standalone));
        let second = if name.contains('-') {
            format!(
                "2. If '{name}' is a Web Component then add 'CUSTOM_ELEMENTS_SCHEMA' to the \
                 {schemas} of this component to suppress this message."
            )
        } else {
            format!(
                "2. To allow any element add 'NO_ERRORS_SCHEMA' to the {schemas} of this component."
            )
        };
        let message = format!(
            "'{name}' is not a known element:\n\
             1. If '{name}' is an Angular component, then verify that it is {}.\n{second}",
            where_to_import(host_is_standalone)
        );
        let span = source_span_for_diagnostics;
        self.push(ErrorCode::SchemaInvalidElement, Source::Template, span, message);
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
        if let Some(message) = self.registry().validate_property(name) {
            self.push(ErrorCode::SchemaInvalidAttribute, Source::Template, span, message);
            return;
        }
        if self.registry().has_property(tag_name, name, schemas) {
            return;
        }
        let tag_name = if self.changes.has(Change::LocalNamesOfTags) {
            split_ns_name(tag_name).1
        } else {
            tag_name
        };
        let decorator = decorator(host_is_standalone);
        let any = format!(
            "To allow any property add 'NO_ERRORS_SCHEMA' to the '{decorator}.schemas' of this \
             component."
        );
        let mut message = unknown_property(tag_name, name);
        if tag_name.starts_with("ng-") {
            let help = format!(
                "\n1. If '{name}' is an Angular directive, then add 'CommonModule' to the \
                 '{decorator}.imports' of this component.\n2. {any}"
            );
            message.push_str(&help);
        } else if tag_name.contains('-') {
            let help = format!(
                "\n1. If '{tag_name}' is an Angular component and it has '{name}' input, then \
                 verify that it is {}.\n2. If '{tag_name}' is a Web Component then add \
                 'CUSTOM_ELEMENTS_SCHEMA' to the '{decorator}.schemas' of this component to \
                 suppress this message.\n3. {any}",
                where_to_import(host_is_standalone)
            );
            message.push_str(&help);
        }
        self.push(ErrorCode::SchemaInvalidAttribute, Source::Template, span, message);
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
        if !is_unclaimed_event_candidate(event_name) {
            return;
        }
        // Events bubble, so a native event of any element may legitimately be observed on this
        // element, regardless of its tag. Some native events do have camelCase names (e.g. the
        // vendor-prefixed `webkitAnimationEnd`, which the schema stores in lowercase), so they have
        // to be exempted explicitly.
        if self.registry().is_known_event_of_any_element(event_name) {
            return;
        }
        // `CUSTOM_ELEMENTS_SCHEMA` signals that custom elements are in use, whose custom events may
        // bubble up to any element in the template. It doesn't exempt elements with a matched
        // component though: those are Angular components rather than custom elements, no matter
        // their tag name.
        let allows_events = |schema: &SchemaMetadata| match schema {
            SchemaMetadata::NoErrors => true,
            SchemaMetadata::CustomElements => !has_component,
        };
        if schemas.iter().any(allows_events) {
            return;
        }
        let message = format!(
            "Event '{event_name}' is not emitted by any directive applied to '{tag_name}' and it \
             isn't a known native DOM event.\n\
             1. If '{event_name}' is an output of a directive, make sure the directive is applied \
             to the element and check the output's name for typos.\n\
             2. If you're listening to a custom event dispatched by a descendant element, \
             dash-separated event names (e.g. 'my-event') are exempt from this check.\n\
             3. To disable this check entirely, set 'strictUnclaimedEventNames' to false or remove \
             it from the compiler options."
        );
        self.push(ErrorCode::UnclaimedEventBinding, Source::Template, span, message);
    }

    fn check_host_element_property(
        &mut self,
        _: TypeCheckId<'_>,
        element: &R3HostElement<'_>,
        name: &str,
        span: SourceRange,
        schemas: &[SchemaMetadata],
    ) {
        let message = self.registry().validate_property(name).or_else(|| {
            let mut tag_names = element.tag_names.iter();
            let tag_name =
                tag_names.find(|tag| !self.registry().has_property(tag, name, schemas))?;
            Some(unknown_property(tag_name, name))
        });
        if let Some(message) = message {
            self.push(ErrorCode::SchemaInvalidAttribute, Source::HostBindings, span, message);
        }
    }
}

fn unknown_property(tag_name: &str, name: &str) -> String {
    format!("Can't bind to '{name}' since it isn't a known property of '{tag_name}'.")
}
