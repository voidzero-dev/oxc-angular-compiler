//! Reads the golden files of this crate. `support::golden` has the parts they share with those of
//! `oxc_angular_binder`.

use std::sync::LazyLock;

use oxc_angular_binder::changes::Changes;
use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_binder::property_mapping::ClassPropertyMapping;
use oxc_angular_binder::t2_api::{DirectiveId, DirectiveMeta};
use oxc_angular_compiler::AngularVersion;
use oxc_angular_tcb::api::{
    DiagnosticSeverity, TcbDirectiveMetadata, TcbInputMapping, TcbReferenceMetadata,
    TcbTypeParameter, TemplateGuardMeta, TemplateGuardType, TypeCheckingConfig,
};
use rustc_hash::FxHashMap;
use serde::Deserialize;

use crate::support::compare;
use crate::support::golden::{self, Directive, Target};

/// The golden files, with their number of cases.
const FILES: [(&str, usize); 14] = [
    ("basic", 3),
    ("cases", 21),
    ("cases_basic", 21),
    ("cases_loose", 21),
    ("components", 19),
    ("diagnostics", 671),
    ("expressions", 5),
    ("expressions_loose", 5),
    ("gen400", 2),
    ("host_bindings", 39),
    ("recovery", 14),
    ("selectorless", 5),
    ("signals", 123),
    ("type_check_block", 244),
];

/// All golden files.
pub static GOLDEN: LazyLock<Vec<(String, BlockFile)>> = LazyLock::new(|| {
    let directory = golden::directory(env!("CARGO_MANIFEST_DIR"), "tcb");
    let files = compare::files(&directory, &FILES).into_iter();
    files
        .map(|(name, count)| {
            let file: BlockFile = golden::read(&directory.join(format!("{name}.json")));
            compare::check_count(&name, count, file.count, file.cases.len());
            (name, file)
        })
        .collect()
});

/// Reading them checks that no file is missing or was cut short.
#[test]
fn are_complete() {
    assert!(!GOLDEN.is_empty());
}

/// The golden file of `oxc_angular_tcb`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockFile {
    /// The number of cases, to notice a file that was cut short.
    pub count: usize,
    pub configs: Vec<Config>,
    #[serde(default)]
    pub directives: Vec<Directive>,
    #[serde(default)]
    pub tcb_directives: Vec<TcbDirective>,
    pub cases: Vec<BlockCase>,
}

/// A call of `generateTypeCheckBlock`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockCase {
    pub name: String,
    #[serde(flatten)]
    pub target: Target,
    /// The nodes of the host element; see `describe::tree`.
    #[serde(default)]
    pub host_tree: Vec<String>,
    /// The name of the function.
    pub function: String,
    /// The `TypeCheckId`.
    pub id: String,
    pub component: Component,
    /// An index into the file's table.
    pub config: usize,
    #[serde(default)]
    pub schemas: Vec<String>,
    #[serde(default)]
    pub is_standalone: bool,
    #[serde(default)]
    pub preserve_whitespaces: bool,
    #[serde(default)]
    pub pipes: Vec<Pipe>,
    /// The directives that upstream converted: `describe::directive_name` and an index into the
    /// file's table.
    #[serde(default)]
    pub tcb_directives: Vec<(String, usize)>,
    #[serde(default)]
    pub env: Environment,
    /// The calls of the schema checker: the method and its arguments after the id.
    #[serde(default)]
    pub schema_calls: Vec<serde_json::Value>,
    /// The calls of the out-of-band recorder, in the same form.
    #[serde(default)]
    pub out_of_band: Vec<serde_json::Value>,
    /// The generated text.
    pub text: String,
}

/// What the environment answered, by what it was asked for.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Environment {
    /// By the key of the reference.
    pub references: FxHashMap<String, String>,
    /// By `<module>#<name>`.
    pub symbols: FxHashMap<String, String>,
    /// By the key of the pipe's reference.
    pub pipes: FxHashMap<String, String>,
    /// By the key of the directive's reference.
    pub constructors: FxHashMap<String, String>,
    /// The statements of each call of `getPreludeStatements`.
    pub prelude: Vec<Vec<String>>,
    /// The requests that added something to the environment, in their order: `reference <key>`,
    /// `symbol <key>`, `pipe <key>`, `constructor <key>` or `directive <name>`.
    pub changes: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Reference {
    pub name: String,
    pub module_name: Option<String>,
    pub is_local: bool,
    pub unexported_diagnostic: Option<String>,
    pub key: String,
    pub node_name_span: Option<(u32, u32)>,
    pub node_file_path: Option<String>,
}

impl Reference {
    pub fn metadata(&self) -> TcbReferenceMetadata<'_> {
        TcbReferenceMetadata {
            name: &self.name,
            module_name: self.module_name.as_deref(),
            is_local: self.is_local,
            unexported_diagnostic: self.unexported_diagnostic.as_deref(),
            key: &self.key,
            node_name_span: self.node_name_span.map(|(start, end)| SourceRange { start, end }),
            node_file_path: self.node_file_path.as_deref(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeParameter {
    pub name: String,
    pub representation: String,
    pub representation_with_default: String,
}

/// Type parameters as upstream has them; an empty list counts as none.
pub fn type_parameters(parameters: &[TypeParameter]) -> Option<Vec<TcbTypeParameter<'_>>> {
    let metadata = parameters.iter().map(|parameter| TcbTypeParameter {
        name: &parameter.name,
        representation: &parameter.representation,
        representation_with_default: &parameter.representation_with_default,
    });
    (!parameters.is_empty()).then(|| metadata.collect())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Component {
    pub r#ref: Reference,
    #[serde(default)]
    pub type_parameters: Vec<TypeParameter>,
    #[serde(default)]
    pub type_arguments: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pipe {
    pub name: String,
    pub r#ref: Reference,
    #[serde(default)]
    pub is_explicitly_deferred: bool,
    pub deferred_blocks: Option<Vec<String>>,
}

/// The fields that `TcbDirectiveMetadata` has and `DirectiveMeta` has not.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[derive(Default)]
pub struct TcbDirective {
    pub r#ref: Reference,
    pub is_generic: bool,
    pub is_standalone: bool,
    pub is_explicitly_deferred: bool,
    pub deferred_blocks: Option<Vec<String>>,
    pub type_parameters: Vec<TypeParameter>,
    pub requires_inline_type_ctor: bool,
    /// The input and the type of its guard.
    pub ng_template_guards: Vec<(String, GuardType)>,
    pub has_ng_template_context_guard: bool,
    pub has_ng_field_directive: bool,
    /// Class properties.
    pub required_inputs: Vec<String>,
    /// Class properties with the text of the type.
    pub transform_types: Vec<(String, String)>,
    pub coerced_input_fields: Vec<String>,
    pub restricted_input_fields: Vec<String>,
    pub string_literal_input_fields: Vec<String>,
    pub undeclared_input_fields: Vec<String>,
    pub public_methods: Vec<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuardType {
    Invocation,
    Binding,
}

pub fn strs(values: &[String]) -> Vec<&str> {
    values.iter().map(String::as_str).collect()
}

impl TcbDirective {
    /// The metadata of a directive of a bound target.
    pub fn metadata<'t>(
        &'t self,
        id: DirectiveId,
        meta: &DirectiveMeta<'t>,
    ) -> TcbDirectiveMetadata<'t> {
        let inputs = meta.inputs.iter().map(|&binding| {
            let property = binding.class_property_name;
            let transform = self.transform_types.iter().find(|(name, _)| name == property);
            TcbInputMapping {
                binding,
                required: self.required_inputs.iter().any(|name| name == property),
                transform_type: transform.map(|(_, text)| text.as_str()),
            }
        });
        let guards = self.ng_template_guards.iter().map(|(input_name, guard)| TemplateGuardMeta {
            input_name,
            guard_type: match guard {
                GuardType::Invocation => TemplateGuardType::Invocation,
                GuardType::Binding => TemplateGuardType::Binding,
            },
        });
        TcbDirectiveMetadata {
            id,
            reference: self.r#ref.metadata(),
            name: meta.name,
            selector: meta.selector,
            is_component: meta.is_component,
            is_generic: self.is_generic,
            is_structural: meta.is_structural,
            is_standalone: self.is_standalone,
            is_explicitly_deferred: self.is_explicitly_deferred,
            deferred_blocks: self.deferred_blocks.as_deref().map(strs),
            preserve_whitespaces: meta.preserve_whitespaces,
            export_as: meta.export_as.clone(),
            match_source: meta.match_source,
            type_parameters: type_parameters(&self.type_parameters),
            inputs: ClassPropertyMapping::new(inputs),
            outputs: meta.outputs.clone(),
            requires_inline_type_ctor: self.requires_inline_type_ctor,
            added_type_ctor: None,
            ng_template_guards: guards.collect(),
            has_ng_template_context_guard: self.has_ng_template_context_guard,
            has_ng_field_directive: self.has_ng_field_directive,
            coerced_input_fields: strs(&self.coerced_input_fields),
            restricted_input_fields: strs(&self.restricted_input_fields),
            string_literal_input_fields: strs(&self.string_literal_input_fields),
            undeclared_input_fields: strs(&self.undeclared_input_fields),
            public_methods: strs(&self.public_methods),
            ng_content_selectors: meta.ng_content_selectors.clone(),
            animation_trigger_names: meta.animation_trigger_names.clone(),
        }
    }
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    Error,
    Warning,
    #[default]
    Suppress,
}

impl From<Severity> for DiagnosticSeverity {
    fn from(severity: Severity) -> Self {
        match severity {
            Severity::Error => Self::Error,
            Severity::Warning => Self::Warning,
            Severity::Suppress => Self::Suppress,
        }
    }
}

/// Declares `Config` with the fields of `TypeCheckingConfig`. A field that neither has would
/// change the output unseen, so unknown ones are an error.
macro_rules! config {
    ($($flag:ident,)*) => {
        /// `TypeCheckingConfig`.
        #[derive(Clone, Copy, Default, Deserialize)]
        #[serde(rename_all = "camelCase", default, deny_unknown_fields)]
        pub struct Config {
            $($flag: bool,)*
            control_flow_preventing_content_projection: Severity,
            unused_standalone_imports: Severity,
        }

        impl From<Config> for TypeCheckingConfig {
            fn from(config: Config) -> Self {
                Self {
                    $($flag: config.$flag,)*
                    control_flow_preventing_content_projection:
                        config.control_flow_preventing_content_projection.into(),
                    unused_standalone_imports: config.unused_standalone_imports.into(),
                    bare_empty_arrays: false,
                    changes: Changes::of(AngularVersion::parse("22.3.0-next.4")),
                }
            }
        }
    };
}

config! {
    check_type_of_input_bindings,
    honor_access_modifiers_for_input_bindings,
    strict_null_input_bindings,
    check_type_of_attributes,
    check_type_of_dom_bindings,
    check_type_of_output_events,
    check_type_of_animation_events,
    check_type_of_dom_events,
    check_unclaimed_event_names,
    check_type_of_dom_references,
    check_type_of_non_dom_references,
    enable_template_type_checker,
    check_type_of_pipes,
    apply_template_context_guards,
    strict_safe_navigation_types,
    check_template_bodies,
    always_check_schema_in_template_bodies,
    use_context_generic_type,
    strict_literal_types,
    use_inline_type_constructors,
    allow_signals_in_two_way_bindings,
    allow_dom_event_assertion,
    check_control_flow_bodies,
    check_unknown_elements,
    check_type_of_ng_template_bindings,
}
