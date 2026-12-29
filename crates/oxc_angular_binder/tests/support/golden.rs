//! Reads the golden files. In them, a field that is null, false or empty is left out.

use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_angular_binder::changes::Changes;
use oxc_angular_binder::directive_matching::{CssSelector, SelectorMatcher, SelectorlessMatcher};
use oxc_angular_binder::offsets::OffsetMap;
use oxc_angular_binder::property_mapping::{Binding, ClassPropertyMapping};
use oxc_angular_binder::t2_api::{
    DirectiveId, DirectiveMeta, ForeignComponentMeta, HostTarget, LegacyAnimationTriggerNames,
    MatchSource, Target as BinderTarget,
};
use oxc_angular_binder::t2_binder::{DirectiveMatcher, R3BoundTarget, R3TargetBinder};
use oxc_angular_compiler::AngularVersion;
use oxc_angular_compiler::ast::r3::{R3HostElement, R3Node};
use oxc_angular_compiler::parser::html::{HtmlParser, remove_whitespaces};
use oxc_angular_compiler::parser::{ParseTemplateOptions, TemplateSyntax};
use oxc_angular_compiler::transform::HtmlToR3Transform;
use oxc_angular_compiler::transform::html_to_r3::{RawLiteral, TransformOptions};
use serde::Deserialize;
use serde::de::DeserializeOwned;

/// The version of the submodule, whose sources the oracle runs.
fn submodule_version() -> Option<AngularVersion> {
    AngularVersion::parse("22.3.0-next.4")
}

/// Where the golden files of a crate are: its own directory, or `$ORACLE_GOLDEN/<crate>` with the
/// files of `main.cjs --out`.
pub fn directory(manifest_dir: &str, name: &str) -> PathBuf {
    match std::env::var_os("ORACLE_GOLDEN") {
        Some(dir) => Path::new(&dir).join(name),
        None => Path::new(manifest_dir).join("tests/golden"),
    }
}

/// Reads a golden file.
pub fn read<T: DeserializeOwned>(path: &Path) -> T {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The golden file of `oxc_angular_binder`.
#[derive(Deserialize)]
pub struct BindingFile {
    /// The number of cases, to notice a file that was cut short.
    pub count: usize,
    #[serde(default)]
    pub directives: Vec<Directive>,
    pub cases: Vec<BindingCase>,
}

/// A call of `R3TargetBinder.bind`.
#[derive(Deserialize)]
pub struct BindingCase {
    pub name: String,
    #[serde(flatten)]
    pub target: Target,
    /// What the bound target answers; see `describe::bound_target`.
    #[serde(default)]
    pub expect: Vec<String>,
    /// The AST; see `describe::tree`. Not in all files.
    pub tree: Option<Vec<String>>,
}

/// What the binder gets.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub template: Option<Template>,
    pub host: Option<Host>,
    /// The directives on the host element, as positions in `directives`.
    #[serde(default)]
    pub host_directives: Vec<u32>,
    /// The directives, as indices into the file's table. The position in this list is the
    /// `DirectiveId`.
    #[serde(default)]
    pub directives: Vec<usize>,
    pub matcher: Option<Matcher>,
    /// The names of the foreign components.
    #[serde(default)]
    pub foreign: Vec<String>,
}

impl Target {
    /// Binds the template and `host`, and calls `f` with the result and the offsets of the template.
    /// `table` has the directives of the file.
    pub fn with_bound<R>(
        &self,
        table: &[Directive],
        host: Option<&R3HostElement<'_>>,
        allocator: &Allocator,
        f: impl for<'t, 'a> FnOnce(&'t R3BoundTarget<'t, 'a>, &'t OffsetMap) -> R,
    ) -> R {
        let parsed = self.template.as_ref().map(|template| template.parse(allocator));
        let (template, offsets) = parsed.unzip();
        let directives: Vec<_> = self.directives.iter().map(|&index| table[index].meta()).collect();
        let matcher = self.matcher.as_ref().map(Matcher::build);
        let foreign = (!self.foreign.is_empty()).then(|| {
            let component = |name| vec![ForeignComponentMeta { name }];
            let entries = self.foreign.iter().map(|name| (name.clone(), component(name.as_str())));
            SelectorlessMatcher::new(entries)
        });
        let binder = R3TargetBinder {
            directives: &directives,
            directive_matcher: matcher.as_ref(),
            foreign_component_matcher: foreign.as_ref(),
            changes: Changes::NEWEST,
        };
        let ids = self.host_directives.iter().copied().map(DirectiveId);
        let host = host.map(|node| HostTarget { node, directives: ids.collect() });
        f(&binder.bind(BinderTarget { template, host }).unwrap(), &offsets.unwrap_or_default())
    }
}

/// A template with its place in the file and the options it was parsed with.
#[derive(Deserialize)]
pub struct Template {
    /// The text as it is in the file.
    #[serde(default)]
    pub text: String,
    /// The UTF-16 offset of the text in the file.
    #[serde(default)]
    pub start: u32,
    /// Whether the text is between the quotes of a literal, where it can have escapes.
    #[serde(default)]
    pub literal: bool,
    #[serde(default)]
    pub options: ParseOptions,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ParseOptions {
    pub preserve_whitespaces: bool,
    pub preserve_line_endings: bool,
    pub blocks: bool,
    pub r#let: bool,
    pub selectorless: bool,
}

/// The arguments of `createHostElement`, and the tag names of the result. All spans are ngtsc's.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    pub r#type: String,
    pub selector: Option<String>,
    #[serde(default)]
    pub tag_names: Vec<String>,
    pub name_span: (u32, u32),
    #[serde(default)]
    pub literals: Vec<HostLiteral>,
    #[serde(default)]
    pub bindings: Vec<HostBinding>,
    #[serde(default)]
    pub listeners: Vec<HostListener>,
}

/// `SourceNode`.
#[derive(Deserialize)]
pub struct SourceNode {
    pub kind: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub text: String,
    pub span: (u32, u32),
}

/// `HostObjectLiteralBinding`.
#[derive(Deserialize)]
pub struct HostLiteral {
    pub key: SourceNode,
    pub value: SourceNode,
    pub span: (u32, u32),
}

/// `HostBindingDecorator`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostBinding {
    pub member_name: SourceNode,
    pub member_span: (u32, u32),
    #[serde(default)]
    pub arguments: Vec<SourceNode>,
    pub decorator_span: (u32, u32),
}

/// `HostListenerDecorator`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostListener {
    pub event_name: Option<SourceNode>,
    pub member_name: SourceNode,
    pub member_span: (u32, u32),
    #[serde(default)]
    pub arguments: Vec<SourceNode>,
    pub decorator_span: (u32, u32),
}

/// The matcher that the binder was made with. Each entry is a key and positions in the list of
/// directives of the case.
#[derive(Deserialize)]
pub struct Matcher(pub MatcherKind, pub Vec<(String, Vec<u32>)>);

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MatcherKind {
    /// The entries are the calls of `SelectorMatcher.addSelectables`.
    Selectors,
    /// The entries are the registry of a `SelectorlessMatcher`.
    Names,
}

impl Matcher {
    /// Makes the matcher.
    pub fn build(&self) -> DirectiveMatcher {
        let ids = |ids: &[u32]| ids.iter().copied().map(DirectiveId).collect::<Vec<_>>();
        let Self(kind, entries) = self;
        match kind {
            MatcherKind::Selectors => {
                let mut matcher = SelectorMatcher::new();
                for (selector, directives) in entries {
                    matcher.add_selectables(CssSelector::parse(selector), ids(directives));
                }
                DirectiveMatcher::Selector(matcher)
            }
            MatcherKind::Names => DirectiveMatcher::Selectorless(SelectorlessMatcher::new(
                entries.iter().map(|(name, directives)| (name.clone(), ids(directives))),
            )),
        }
    }
}

/// The fields of `DirectiveMeta`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[derive(Default)]
#[expect(clippy::struct_field_names, reason = "upstream's names")]
pub struct Directive {
    pub name: String,
    pub key: String,
    pub selector: Option<String>,
    pub is_component: bool,
    pub is_structural: bool,
    pub is_host_directive: bool,
    pub export_as: Option<Vec<String>>,
    pub inputs: Vec<InputOrOutput>,
    pub outputs: Vec<InputOrOutput>,
    pub preserve_whitespaces: bool,
    pub ng_content_selectors: Option<Vec<String>>,
    pub animation_trigger_names: Option<AnimationTriggerNames>,
}

/// The class property, the binding property, and whether it is a signal.
#[derive(Deserialize)]
pub struct InputOrOutput(pub String, pub String, pub bool);

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AnimationTriggerNames {
    pub includes_dynamic_animations: bool,
    pub static_trigger_names: Vec<String>,
}

fn strs(values: &[String]) -> Vec<&str> {
    values.iter().map(String::as_str).collect()
}

impl Directive {
    pub fn meta(&self) -> DirectiveMeta<'_> {
        fn mapping(bindings: &[InputOrOutput]) -> ClassPropertyMapping<Binding<'_>> {
            ClassPropertyMapping::new(bindings.iter().map(
                |InputOrOutput(class, binding, signal)| Binding {
                    class_property_name: class,
                    binding_property_name: binding,
                    is_signal: *signal,
                },
            ))
        }
        DirectiveMeta {
            name: &self.name,
            ref_key: &self.key,
            selector: self.selector.as_deref(),
            is_component: self.is_component,
            inputs: mapping(&self.inputs),
            outputs: mapping(&self.outputs),
            export_as: self.export_as.as_deref().map(strs),
            is_structural: self.is_structural,
            ng_content_selectors: self.ng_content_selectors.as_deref().map(strs),
            preserve_whitespaces: self.preserve_whitespaces,
            animation_trigger_names: self.animation_trigger_names.as_ref().map(|names| {
                LegacyAnimationTriggerNames {
                    includes_dynamic_animations: names.includes_dynamic_animations,
                    static_trigger_names: strs(&names.static_trigger_names),
                }
            }),
            match_source: if self.is_host_directive {
                MatchSource::HostDirective
            } else {
                MatchSource::Selector
            },
        }
    }
}

impl Template {
    /// Parses the template as `parseTemplate` does.
    pub fn parse<'a>(&self, allocator: &'a Allocator) -> (&'a [R3Node<'a>], OffsetMap) {
        let (text, mut offsets) = if self.literal {
            OffsetMap::of_literal(&self.text, self.start).expect("ngtsc has parsed the literal")
        } else {
            (self.text.clone(), OffsetMap::new(&self.text, self.start))
        };
        let text: &'a str = allocator.alloc_str(&text);
        let options = ParseTemplateOptions {
            preserve_whitespaces: self.options.preserve_whitespaces,
            preserve_line_endings: self.options.preserve_line_endings,
            enable_block_syntax: self.options.blocks,
            enable_let_syntax: self.options.r#let,
            enable_selectorless: self.options.selectorless,
            tokenize_expansion_forms: true,
            syntax: TemplateSyntax::of(submodule_version()),
            leading_trivia_chars: None,
            ..ParseTemplateOptions::default()
        };
        let html = HtmlParser::with_options(allocator, text, "", &options).parse();
        if !html.errors.is_empty() {
            return (&[], offsets);
        }
        offsets.add_expressions(&html.nodes);
        let untrimmed = &*allocator.alloc(html.nodes);
        let nodes = if self.options.preserve_whitespaces {
            untrimmed
        } else {
            &*allocator.alloc(remove_whitespaces(allocator, untrimmed, true))
        };
        let raw = (self.literal && self.text.contains('\\')).then(|| RawLiteral {
            text: allocator.alloc_str(&self.text),
            is_template_literal: false,
        });
        let options = TransformOptions {
            angular_version: submodule_version(),
            ..TransformOptions::default()
        };
        let r3 = HtmlToR3Transform::new(allocator, text, options)
            .with_untrimmed_nodes(untrimmed)
            .with_raw_literal(raw)
            .with_selectorless(self.options.selectorless)
            .transform(nodes);
        (allocator.alloc(r3.nodes), offsets)
    }
}
