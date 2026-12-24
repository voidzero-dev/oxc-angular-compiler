//! Codes of ngtsc's errors, and the links to their guides.
//!
//! Ports `ngtsc/diagnostics/src/{error_code,util,error_details_base_url}.ts`, and
//! `addMessageTextDetails` of `ngtsc/core/src/compiler.ts`.

use oxc_angular_binder::changes::{Change, Changes};
use oxc_angular_compiler::AngularVersion;

use crate::diagnostic::{Diagnostic, ng_code};

/// `DOC_PAGE_BASE_URL`: where the documentation of a version is.
pub fn doc_page_base_url(version: Option<AngularVersion>) -> String {
    let changes = Changes::of(version);
    match version {
        Some(_) if !changes.has(Change::VersionedDocumentation) => {
            "https://angular.dev".to_string()
        }
        Some(version) if !changes.has(Change::NextDocumentation) => {
            format!("https://v{}.angular.dev", version.major)
        }
        _ => "https://next.angular.dev".to_string(),
    }
}

/// `EXTENDED_ERROR_DETAILS_PAGE_BASE_URL`: where the extended diagnostics of a version are
/// documented.
pub fn extended_error_details_page_base_url(version: Option<AngularVersion>) -> String {
    let major = version.map_or(NEWEST_MAJOR, |version| version.major);
    // The version at head is `0.0.0-PLACEHOLDER`.
    let sub_domain = if major == u32::MAX { String::new() } else { format!("v{major}.") };
    format!("https://{sub_domain}angular.dev/extended-diagnostics")
}

/// The major of the version that this crate ports.
const NEWEST_MAJOR: u32 = 22;

/// `UNKNOWN_ERROR_CODE` (`transformers/api.ts`): what is wrong is not an error of the project.
pub const UNKNOWN_ERROR_CODE: i32 = 500;

/// `ErrorCode`: the errors that this crate reports, without the sign.
///
/// The sign says whether there is a guide; see [`has_guide`].
pub mod code {
    pub const SYMBOL_NOT_EXPORTED: u32 = 3001;
    pub const CONFIG_FLAT_MODULE_NO_INDEX: u32 = 4001;
    pub const CONFIG_STRICT_TEMPLATES_IMPLIES_FULL_TEMPLATE_TYPECHECK: u32 = 4002;
    pub const CONFIG_EXTENDED_DIAGNOSTICS_IMPLIES_STRICT_TEMPLATES: u32 = 4003;
    pub const CONFIG_EXTENDED_DIAGNOSTICS_UNKNOWN_CATEGORY_LABEL: u32 = 4004;
    pub const CONFIG_EXTENDED_DIAGNOSTICS_UNKNOWN_CHECK: u32 = 4005;
    pub const CONFIG_EMIT_DECLARATION_ONLY_UNSUPPORTED: u32 = 4006;
    pub const TEMPLATE_PARSE_ERROR: u32 = 5002;
    pub const WRITE_TO_READ_ONLY_VARIABLE: u32 = 8005;
    pub const ILLEGAL_LET_WRITE: u32 = 8015;
    pub const DEFER_TRIGGER_MISCONFIGURATION: u32 = 8021;
    pub const FOREIGN_COMPONENT_UNSUPPORTED_BINDING: u32 = 8025;
    pub const INVALID_CONTENT_PLACEMENT: u32 = 8026;
    pub const FOREIGN_COMPONENT_CONTENT_UNNECESSARY_FOR_CHILDREN: u32 = 8027;
    pub const CONFLICTING_CONTENT_DECLARATION: u32 = 8028;
    pub const CONFLICTING_CONTENT_AND_PROPERTY: u32 = 8029;
    pub const INVALID_BANANA_IN_BOX: u32 = 8101;
    pub const NULLISH_COALESCING_NOT_NULLABLE: u32 = 8102;
    pub const MISSING_CONTROL_FLOW_DIRECTIVE: u32 = 8103;
    pub const TEXT_ATTRIBUTE_NOT_BINDING: u32 = 8104;
    pub const MISSING_NGFOROF_LET: u32 = 8105;
    pub const SUFFIX_NOT_SUPPORTED: u32 = 8106;
    pub const OPTIONAL_CHAIN_NOT_NULLABLE: u32 = 8107;
    pub const SKIP_HYDRATION_NOT_STATIC: u32 = 8108;
    pub const INTERPOLATED_SIGNAL_NOT_INVOKED: u32 = 8109;
    pub const UNINVOKED_FUNCTION_IN_EVENT_BINDING: u32 = 8111;
    pub const UNUSED_LET_DECLARATION: u32 = 8112;
    pub const UNUSED_STANDALONE_IMPORTS: u32 = 8113;
    pub const UNPARENTHESIZED_NULLISH_COALESCING: u32 = 8114;
    pub const UNINVOKED_TRACK_FUNCTION: u32 = 8115;
    pub const MISSING_STRUCTURAL_DIRECTIVE: u32 = 8116;
    pub const UNINVOKED_FUNCTION_IN_TEXT_INTERPOLATION: u32 = 8117;
    pub const NUMERIC_CSS_PROPERTY_REQUIRES_UNIT: u32 = 8119;
}

/// Whether there is a guide for the error: its member of `ErrorCode` is negative.
fn has_guide(code: u32, changes: Changes) -> bool {
    match code {
        1001 | 2003 | 2009 | 3003 | 6100 | 8001 | 8002 | 8003 | 8011 | 8023 | 8024 => {
            changes.has(Change::GuideLinks)
        }
        8022 => changes.has(Change::FormFieldGuide),
        _ => false,
    }
}

/// `appendMessageText`.
pub(crate) fn append_message_text(message: &mut String, text: &str) {
    if !message.is_empty() {
        let ends_sentence = message.ends_with(['.', ',', ';', '!', '?', '\n']);
        message.push_str(if ends_sentence { " " } else { ". " });
    }
    message.push_str(text);
}

/// `addMessageTextDetails`: adds the link to the guide of an error, if there is one.
pub fn add_message_text_details(
    diagnostic: &mut Diagnostic,
    changes: Changes,
    doc_page_base_url: &str,
) {
    if let Some(code) = ng_code(diagnostic.code).filter(|&code| has_guide(code, changes)) {
        let details = format!("Find more at {doc_page_base_url}/errors/NG{code}");
        append_message_text(&mut diagnostic.message.text, &details);
    }
}
