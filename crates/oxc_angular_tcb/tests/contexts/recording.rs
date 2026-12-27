//! Reads the recordings of whole check files, which `tools/oracle/contexts.cjs` makes, and gives
//! them to the port as if a project had them.
//!
//! In the files, a field that is null, false or empty is left out. A number that names something is
//! its place in a table of the case.

use std::borrow::Cow;

use oxc_angular_binder::directive_matching::SelectorlessMatcher;
use oxc_angular_binder::dom_element_schema::SchemaMetadata;
use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_binder::property_mapping::{Binding, ClassPropertyMapping};
use oxc_angular_binder::t2_api::{
    DirectiveId, DirectiveMeta, ForeignComponentMeta, LegacyAnimationTriggerNames, MatchSource,
};
use oxc_angular_project::ids::{ClassId, FileId};
use oxc_angular_project::inheritance::{FlatDirective, FlatInput};
use oxc_angular_project::record::{
    BaseClass, ClassPlace, ClassRecord, Constructor, DirectiveRecord, GuardKind, InputRecord,
    InputTransform, Local, Root, SymbolRef, TemplateGuard, TypeHole, TypeParameter, TypeText,
};
use oxc_angular_project::reference::{Owner, Reference};
use oxc_angular_project::registry::{Deferral, EmitInto, Emitted};
use oxc_angular_project::scope::{ScopeDirective, ScopePipe, TypeCheckScope};
use oxc_angular_tcb::ngtsc::reference_emitter::{EmitFlags, ReferenceEmitter, TransformType};
use oxc_span::Span;
use serde::Deserialize;

use crate::golden::{Config, GuardType, strs};
use crate::support::golden::{AnimationTriggerNames, Host, Matcher, Template};

/// A golden file.
#[derive(Deserialize)]
pub struct ContextFile {
    /// For a project: its source files, in the order of the program.
    #[serde(default)]
    pub sources: Vec<String>,
    /// The number of cases, to notice a file that was cut short.
    pub count: usize,
    pub cases: Vec<Case>,
}

/// A `TypeCheckContextImpl`, or a `TypeCheckFile` that was made without one.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Case {
    pub name: String,
    pub mode: Mode,
    pub config: Config,
    #[serde(default)]
    pub files: Vec<File>,
    #[serde(default)]
    pub classes: Vec<Class>,
    /// The references to classes.
    #[serde(default)]
    pub references: Vec<ClassReference>,
    /// What the names in types are.
    #[serde(default)]
    pub symbols: Vec<Symbol>,
    #[serde(default)]
    pub directives: Vec<Directive>,
    /// The calls of `addDirective` and `addInlineTypeCtor`.
    #[serde(default)]
    pub calls: Vec<Call>,
    /// What `finalize` returned: the paths and texts.
    #[serde(default)]
    pub updates: Vec<(String, String)>,
    /// The diagnostics of the blocks, by check file.
    #[serde(default)]
    pub genesis: Vec<(String, Vec<Diagnostic>)>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    /// `InliningMode.InlineOps`
    Inline,
    /// `InliningMode.Error`
    Error,
    /// `InliningMode.CopySourceToTcb`
    Copy,
    /// There is no context.
    File,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct File {
    pub path: String,
    #[serde(default)]
    pub is_declaration: bool,
    /// Only for a file that code goes into.
    pub text: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Class {
    #[serde(default)]
    file: usize,
    #[serde(default)]
    name: String,
    /// `node.pos`
    #[serde(default)]
    pos: u32,
    span: (u32, u32),
    #[serde(default)]
    name_span: (u32, u32),
    #[serde(default)]
    type_parameters: Vec<Parameter>,
}

#[derive(Deserialize)]
struct Parameter {
    name: String,
    /// With a space after each: `const `.
    #[serde(default)]
    modifiers: String,
    constraint: Option<Type>,
    default: Option<Type>,
}

/// A type as its own file has it. The places in it are UTF-16 units.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Type {
    text: String,
    /// The places with a name, and the symbol.
    #[serde(default)]
    names: Vec<(u32, u32, usize)>,
    /// The places with a literal, and its text in another file.
    #[serde(default)]
    literals: Vec<(u32, u32, String)>,
    #[serde(default)]
    is_ineligible: bool,
}

#[derive(Deserialize)]
pub struct ClassReference {
    #[serde(default)]
    class: usize,
    #[serde(default)]
    answers: Vec<Answer>,
}

/// The declaration that a name leads to, together with the module it is known by.
#[derive(Deserialize)]
pub struct Symbol {
    /// The name of a type parameter of the same class.
    parameter: Option<String>,
    #[serde(default)]
    answers: Vec<Answer>,
}

/// An answer of `ReferenceEmitter.emit`: the file, `source` or `check`, and the `ImportFlags`; and
/// what they lead to.
#[derive(Deserialize)]
struct Answer((usize, String, u32), Expression);

#[derive(Deserialize)]
#[serde(untagged)]
enum Expression {
    Error { error: String },
    Local { local: String },
    Import { module: String, name: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[expect(clippy::struct_field_names, reason = "the names of upstream")]
pub struct Directive {
    #[serde(default)]
    pub r#ref: usize,
    selector: Option<String>,
    #[serde(default)]
    is_component: bool,
    #[serde(default)]
    is_standalone: bool,
    #[serde(default)]
    is_structural: bool,
    /// Whether the metadata denies the type parameters of the class.
    #[serde(default)]
    is_not_generic: bool,
    #[serde(default)]
    is_host_directive: bool,
    #[serde(default)]
    is_explicitly_deferred: bool,
    deferred_blocks: Option<Vec<String>>,
    export_as: Option<Vec<String>>,
    #[serde(default)]
    inputs: Vec<Input>,
    #[serde(default)]
    outputs: Vec<(String, String)>,
    #[serde(default)]
    preserve_whitespaces: bool,
    ng_content_selectors: Option<Vec<String>>,
    animation_trigger_names: Option<AnimationTriggerNames>,
    #[serde(default)]
    ng_template_guards: Vec<(String, GuardType)>,
    #[serde(default)]
    has_ng_template_context_guard: bool,
    #[serde(default)]
    has_ng_field_directive: bool,
    #[serde(default)]
    coerced_input_fields: Vec<String>,
    #[serde(default)]
    restricted_input_fields: Vec<String>,
    #[serde(default)]
    string_literal_input_fields: Vec<String>,
    #[serde(default)]
    undeclared_input_fields: Vec<String>,
    #[serde(default)]
    public_methods: Vec<String>,
}

#[derive(Deserialize)]
pub struct Input {
    class: String,
    binding: String,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    signal: bool,
    transform: Option<Type>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Call {
    #[serde(default)]
    pub r#ref: usize,
    /// For `addInlineTypeCtor`.
    pub type_ctor: Option<TypeCtor>,
    matcher: Option<Matcher>,
    /// The names of the foreign components.
    #[serde(default)]
    foreign: Vec<String>,
    pub template: Option<Template>,
    /// Where the template is. Only for the component of a project.
    pub mapping: Option<Mapping>,
    /// The messages of the template's parser, with their places.
    #[serde(default)]
    pub parse_errors: Vec<(String, u32, u32)>,
    pub host: Option<Host>,
    #[serde(default)]
    host_directives: Vec<u32>,
    #[serde(default)]
    schemas: Vec<String>,
    #[serde(default)]
    pipes: Vec<Pipe>,
    #[serde(default)]
    pub is_standalone: bool,
    #[serde(default)]
    pub preserve_whitespaces: bool,
}

/// A `TemplateSourceMapping`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Mapping {
    pub r#type: String,
    /// The expression of `template` or `templateUrl`, if the template is not in it.
    pub node: Option<(u32, u32)>,
    pub file: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeCtor {
    #[serde(default)]
    pub inputs: Vec<Input>,
    #[serde(default)]
    pub coerced_input_fields: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pipe {
    /// The name in the map, which a spec can choose.
    key: String,
    /// A pipe without a name has only its class, which is the key.
    name: Option<String>,
    #[serde(default)]
    r#ref: usize,
    #[serde(default)]
    is_explicitly_deferred: bool,
    deferred_blocks: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnostic {
    pub id: String,
    /// `ts.DiagnosticCategory`
    #[serde(default)]
    pub category: u32,
    pub code: i32,
    pub message: String,
    pub span: (u32, u32),
    #[serde(default)]
    pub related: Vec<Related>,
    /// Whether it is about the class and not its template.
    #[serde(default)]
    pub is_in_class: bool,
}

#[derive(Deserialize)]
pub struct Related {
    pub text: String,
    pub span: (u32, u32),
    pub file: Option<String>,
}

fn file_id(index: usize) -> FileId {
    FileId(u32::try_from(index).unwrap())
}

fn range((start, end): (u32, u32)) -> SourceRange {
    SourceRange { start, end }
}

/// The records of a case, as a project would have them.
pub struct Records<'r> {
    case: &'r Case,
    classes: Vec<ClassRecord>,
    /// The classes without their type parameters.
    not_generic: Vec<ClassRecord>,
    /// Something that only one class has.
    keys: Vec<String>,
    directives: Vec<(DirectiveRecord, Vec<InputRecord>)>,
    references: Vec<Reference<'r>>,
    deferrals: Vec<Deferral<'r>>,
    pipe_deferrals: Vec<Vec<Deferral<'r>>>,
    schemas: Vec<Vec<SchemaMetadata>>,
}

impl Type {
    fn record(&self) -> TypeText {
        let bytes: Vec<u32> = self
            .text
            .char_indices()
            .flat_map(|(at, c)| std::iter::repeat_n(at, c.len_utf16()))
            .chain([self.text.len()])
            .map(|at| u32::try_from(at).unwrap())
            .collect();
        let at = |start: u32, end: u32| Span::new(bytes[start as usize], bytes[end as usize]);
        let names = self.names.iter().map(|&(start, end, symbol)| TypeHole::Name {
            at: at(start, end),
            symbol: SymbolRef::new(Root::Global(symbol.to_string().as_str().into())),
        });
        let literals = self.literals.iter().map(|(start, end, text)| TypeHole::Literal {
            at: at(*start, *end),
            text: text.as_str().into(),
        });
        let mut holes: Vec<_> = names.chain(literals).collect();
        holes.sort_by_key(|hole| hole.at().start);
        TypeText {
            text: self.text.as_str().into(),
            holes: holes.into(),
            is_ineligible: self.is_ineligible,
        }
    }
}

impl Input {
    fn record(&self) -> InputRecord {
        let transform = self.transform.as_ref().map(|ty| {
            Box::new(match ty.text.as_str() {
                "unknown" => InputTransform::Unknown,
                _ => InputTransform::Type(ty.record()),
            })
        });
        InputRecord {
            class_property_name: self.class.as_str().into(),
            binding_property_name: self.binding.as_str().into(),
            required: self.required,
            is_signal: self.signal,
            transform,
        }
    }

    pub fn transform_type(&self) -> Option<&str> {
        self.transform.as_ref().map(|ty| ty.text.as_str())
    }

    pub fn binding(&self) -> Binding<'_> {
        Binding {
            class_property_name: &self.class,
            binding_property_name: &self.binding,
            is_signal: self.signal,
        }
    }
}

fn deferral(is_explicitly_deferred: bool, blocks: Option<&Vec<String>>) -> Deferral<'_> {
    match blocks {
        _ if !is_explicitly_deferred => Deferral::None,
        None => Deferral::AnyBlock,
        Some(blocks) => Deferral::Blocks(strs(blocks)),
    }
}

impl Case {
    /// The name of the class of a reference.
    pub fn class_name(&self, reference: usize) -> &str {
        &self.classes[self.references[reference].class].name
    }

    /// The class of a reference. Each file has all classes of the case, so that the place of a class
    /// is that in the table.
    pub fn class_of(&self, reference: usize) -> ClassId {
        let index = self.references[reference].class;
        ClassId { file: file_id(self.classes[index].file), index: u32::try_from(index).unwrap() }
    }

    pub fn records(&self) -> Records<'_> {
        let classes = self.classes.iter().map(|class| {
            let parameters = class.type_parameters.iter().map(|parameter| TypeParameter {
                name: parameter.name.as_str().into(),
                modifiers: parameter.modifiers.as_str().into(),
                constraint: parameter.constraint.as_ref().map(Type::record),
                default: parameter.default.as_ref().map(Type::record),
            });
            ClassRecord {
                name: class.name.as_str().into(),
                place: Local(ClassPlace {
                    full_start: class.pos,
                    class: range(class.span),
                    name: range(class.name_span),
                }),
                is_top_level: true,
                blocks: Box::default(),
                needs_others: false,
                is_pending: false,
                type_parameters: parameters.collect(),
                base: BaseClass::None,
                constructor: Constructor::Inherited,
                injected: Box::default(),
                statics: Box::default(),
                directive: None,
                pipe: None,
                ng_module: None,
                errors: Local(Box::default()),
                injectable: None,
                is_abstract: false,
                is_injectable: false,
                is_compiled: false,
                has_invalid_constructor: false,
                is_undecorated: false,
            }
        });
        let directives = self.directives.iter().map(|directive| {
            let guards = directive.ng_template_guards.iter().map(|(name, kind)| TemplateGuard {
                input_name: name.as_str().into(),
                kind: match kind {
                    GuardType::Invocation => GuardKind::Invocation,
                    GuardType::Binding => GuardKind::Binding,
                },
            });
            let record = DirectiveRecord {
                is_standalone: directive.is_standalone,
                ng_template_guards: guards.collect(),
                has_ng_template_context_guard: directive.has_ng_template_context_guard,
                has_ng_field_directive: directive.has_ng_field_directive,
                ..DirectiveRecord::default()
            };
            (record, directive.inputs.iter().map(Input::record).collect())
        });
        // The owner says which of several references to a class it is.
        let references = (0..self.references.len()).map(|index| Reference {
            owner: Owner::Module { specifier: "", from: file_id(index) },
            ..Reference::to(self.class_of(index))
        });
        let schemas = self.calls.iter().map(|call| {
            let schema = |name: &String| match name.as_str() {
                "custom-elements" => SchemaMetadata::CustomElements,
                "no-errors-schema" => SchemaMetadata::NoErrors,
                name => panic!("unknown schema {name}"),
            };
            call.schemas.iter().map(schema).collect()
        });
        let pipe_deferrals = self.calls.iter().map(|call| {
            let of = |pipe: &'_ Pipe| pipe.is_explicitly_deferred;
            let pipes = call.pipes.iter();
            pipes.map(|pipe| deferral(of(pipe), pipe.deferred_blocks.as_ref())).collect()
        });
        let classes: Vec<_> = classes.collect();
        let not_generic = classes
            .iter()
            .map(|class| ClassRecord { type_parameters: Box::default(), ..class.clone() });
        Records {
            case: self,
            not_generic: not_generic.collect(),
            classes,
            keys: (0..self.classes.len()).map(|index| index.to_string()).collect(),
            directives: directives.collect(),
            references: references.collect(),
            deferrals: self
                .directives
                .iter()
                .map(|it| deferral(it.is_explicitly_deferred, it.deferred_blocks.as_ref()))
                .collect(),
            pipe_deferrals: pipe_deferrals.collect(),
            schemas: schemas.collect(),
        }
    }
}

impl<'r> Records<'r> {
    /// The reference that a call is for.
    pub fn reference(&self, call: &Call) -> &Reference<'r> {
        &self.references[call.r#ref]
    }

    /// The directives of the case, merged with those that they inherit from.
    pub fn flat_directives(&'r self) -> Vec<FlatDirective<'r>> {
        let flat = self.case.directives.iter().zip(&self.directives).map(|(it, (own, inputs))| {
            let class = self.case.class_of(it.r#ref);
            let inputs = inputs.iter().map(|record| FlatInput {
                record,
                binding_property_name: &record.binding_property_name,
                file: class.file,
            });
            let outputs = it.outputs.iter().map(|(class_property_name, binding_property_name)| {
                Binding { class_property_name, binding_property_name, is_signal: false }
            });
            let records = if it.is_not_generic { &self.not_generic } else { &self.classes };
            FlatDirective {
                class,
                record: &records[class.index as usize],
                own,
                is_dynamic: false,
                inputs: ClassPropertyMapping::new(inputs),
                outputs: ClassPropertyMapping::new(outputs),
                is_structural: it.is_structural,
                coerced_input_fields: strs(&it.coerced_input_fields),
                restricted_input_fields: strs(&it.restricted_input_fields),
                string_literal_input_fields: strs(&it.string_literal_input_fields),
                undeclared_input_fields: strs(&it.undeclared_input_fields),
                public_methods: strs(&it.public_methods),
                host_directives: None,
                files: Vec::new(),
            }
        });
        flat.collect()
    }

    /// The scope of a call, with only the directives that its matcher has.
    pub fn scope(&'r self, call: usize, flat: &'r [FlatDirective<'r>]) -> TypeCheckScope<'r> {
        let it = &self.case.calls[call];
        // The matcher has places in the table.
        let mut used: Vec<u32> = it.host_directives.clone();
        used.extend(it.matcher.iter().flat_map(|matcher| &matcher.1).flat_map(|(_, ids)| ids));
        used.sort_unstable();
        used.dedup();
        let id = |place: &u32| u32::try_from(used.binary_search(place).unwrap()).unwrap();
        let matcher = it.matcher.as_ref().map(|Matcher(kind, groups)| {
            let groups = groups.iter();
            let groups = groups.map(|(name, ids)| (name.clone(), ids.iter().map(id).collect()));
            Matcher(*kind, groups.collect()).build()
        });
        let foreign = (!it.foreign.is_empty()).then(|| {
            let component = |name| vec![ForeignComponentMeta { name }];
            let entries = it.foreign.iter().map(|name| (name.clone(), component(name.as_str())));
            SelectorlessMatcher::new(entries)
        });
        let pipes = it.pipes.iter().zip(&self.pipe_deferrals[call]);
        TypeCheckScope {
            metas: used.iter().map(|&place| self.meta(place as usize, flat)).collect(),
            directives: used
                .iter()
                .map(|&place| {
                    let directive = &flat[place as usize];
                    ScopeDirective {
                        reference: self.references[self.case.directives[place as usize].r#ref]
                            .clone(),
                        directive,
                        inputs: &directive.inputs,
                        outputs: &directive.outputs,
                        deferral: &self.deferrals[place as usize],
                        match_source: MatchSource::Selector,
                    }
                })
                .collect(),
            matcher,
            foreign_matcher: foreign,
            pipes_by_name: (0..).zip(&it.pipes).map(|(at, pipe)| (pipe.key.as_str(), at)).collect(),
            pipes: pipes
                .map(|(pipe, deferral)| ScopePipe {
                    name: pipe.name.as_deref().unwrap_or(&pipe.key),
                    reference: &self.references[pipe.r#ref],
                    deferral,
                })
                .collect(),
            schemas: &self.schemas[call],
            directives_on_host: Some(
                it.host_directives.iter().map(|place| DirectiveId(id(place))).collect(),
            ),
            ..TypeCheckScope::default()
        }
    }

    fn meta(&'r self, place: usize, flat: &'r [FlatDirective<'r>]) -> DirectiveMeta<'r> {
        let (it, flat) = (&self.case.directives[place], &flat[place]);
        let inputs = flat.inputs.iter().map(FlatInput::binding);
        DirectiveMeta {
            name: &flat.record.name,
            ref_key: &self.keys[flat.class.index as usize],
            selector: it.selector.as_deref(),
            is_component: it.is_component,
            inputs: ClassPropertyMapping::new(inputs),
            outputs: flat.outputs.clone(),
            export_as: it.export_as.as_deref().map(strs),
            is_structural: it.is_structural,
            ng_content_selectors: it.ng_content_selectors.as_deref().map(strs),
            preserve_whitespaces: it.preserve_whitespaces,
            animation_trigger_names: it.animation_trigger_names.as_ref().map(|names| {
                LegacyAnimationTriggerNames {
                    includes_dynamic_animations: names.includes_dynamic_animations,
                    static_trigger_names: strs(&names.static_trigger_names),
                }
            }),
            match_source: if it.is_host_directive {
                MatchSource::HostDirective
            } else {
                MatchSource::Selector
            },
        }
    }
}

/// Finds the answer that upstream got. A question that it did not ask is an error of the port.
fn answer<'r>(
    what: &str,
    answers: &'r [Answer],
    into: EmitInto,
    flags: EmitFlags,
) -> Result<Emitted<'r>, String> {
    let (file, kind) = match into {
        EmitInto::CheckFile(file) => (file, "check"),
        EmitInto::SourceFile(file) => (file, "source"),
    };
    let flags = match flags {
        EmitFlags::Value => 0b00010,
        EmitFlags::Type | EmitFlags::TypeOrGlobal => 0b01110,
        EmitFlags::Transform => 0b10110,
    };
    let asked = (file.0 as usize, kind, flags);
    let answer = answers
        .iter()
        .find(|Answer((file, kind, flags), _)| (*file, kind.as_str(), *flags) == asked);
    match answer.map(|Answer(_, answer)| answer) {
        Some(Expression::Error { error }) => Err(error.clone()),
        Some(Expression::Local { local }) => Ok(Emitted::Local(local)),
        Some(Expression::Import { module, name }) => {
            Ok(Emitted::Imported { module: Cow::Borrowed(module), name })
        }
        None => panic!("ngtsc did not ask for {what} with {asked:?}"),
    }
}

/// Answers as ngtsc's emitter did.
pub struct RecordedEmitter<'r>(pub &'r Records<'r>);

impl<'r> ReferenceEmitter<'r> for RecordedEmitter<'r> {
    fn class(&self, class: ClassId) -> &'r ClassRecord {
        &self.0.classes[class.index as usize]
    }

    fn path(&self, file: FileId) -> &'r str {
        &self.0.case.files[file.0 as usize].path
    }

    fn source_text(&self, file: FileId) -> Option<Cow<'r, str>> {
        self.0.case.files[file.0 as usize].text.as_deref().map(Cow::Borrowed)
    }

    fn is_declaration_file(&self, file: FileId) -> bool {
        self.0.case.files[file.0 as usize].is_declaration
    }

    fn transform_type(&self, input: &FlatInput<'r>) -> Option<TransformType<'r>> {
        Some(match input.record.transform.as_deref()? {
            InputTransform::Unknown => TransformType::Unknown,
            InputTransform::Type(text) => {
                TransformType::Type { text, file: input.file, owner: Owner::None }
            }
            InputTransform::Function(..) => panic!("ngtsc has resolved the function"),
        })
    }

    fn emit_class(
        &self,
        reference: &Reference<'r>,
        into: EmitInto,
        flags: EmitFlags,
    ) -> Result<Emitted<'r>, String> {
        let Owner::Module { from: FileId(index), .. } = reference.owner else { unreachable!() };
        let known = &self.0.case.references[index as usize];
        let name = &self.0.case.classes[known.class].name;
        answer(name, &known.answers, into, flags)
    }

    fn emit_type(
        &self,
        _: FileId,
        name: &'r SymbolRef,
        _: Owner<'r>,
        into: EmitInto,
        flags: EmitFlags,
    ) -> Result<Emitted<'r>, String> {
        let Root::Global(index) = &name.root else { unreachable!() };
        let symbol = &self.0.case.symbols[index.parse::<usize>().unwrap()];
        match &symbol.parameter {
            Some(parameter) => Ok(Emitted::Local(parameter)),
            None if symbol.answers.is_empty() => Err("nothing declares it".to_string()),
            None => answer(&format!("symbol {index}"), &symbol.answers, into, flags),
        }
    }
}
