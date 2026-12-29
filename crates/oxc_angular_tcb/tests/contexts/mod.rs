//! Compares whole check files, the sources with inline blocks, and the diagnostics of the blocks
//! with those of ngtsc.

pub mod recording;

use std::fmt::Write;

use oxc_allocator::Allocator;
use oxc_angular_binder::changes::Changes;
use oxc_angular_binder::offsets::OffsetMap;
use oxc_angular_binder::property_mapping::ClassPropertyMapping;
use oxc_angular_binder::t2_api::{HostTarget, Target};
use oxc_angular_binder::t2_binder::R3TargetBinder;
use oxc_angular_project::ids::{ClassId, FileId};
use oxc_angular_project::options::Options;
use oxc_angular_tcb::api::{TcbInputMapping, TypeCheckId, TypeCheckingConfig};
use oxc_angular_tcb::ngtsc::check_file::CheckFile;
use oxc_angular_tcb::ngtsc::context::{InliningMode, TypeCheckContext};
use oxc_angular_tcb::ngtsc::diagnostics::{Category, Diagnostic, RelatedFile, Source};
use oxc_angular_tcb::ngtsc::dom::RegistryDomSchemaChecker;
use oxc_angular_tcb::ngtsc::oob::OutOfBandDiagnosticRecorderImpl;
use oxc_angular_tcb::ngtsc::project::{TemplateText, parse_template};
use oxc_angular_tcb::ngtsc::reference_emit_environment::Services;
use oxc_angular_tcb::ngtsc::reference_emitter::ReferenceEmitter;
use oxc_angular_tcb::ngtsc::tcb_adapter::{CheckedClass, Conversions};
use oxc_angular_tcb::ngtsc::type_check_file::TypeCheckFile;
use oxc_angular_tcb::ops::context::TcbGenericContextBehavior;
use rustc_hash::FxHashMap;

use crate::golden::strs;
use crate::host_elements::HostFile;
use crate::support::compare::{self, Comparison};
use crate::support::golden;
use recording::{Call, Case, ContextFile, Mode, RecordedEmitter};

/// The golden files, with their number of cases.
const FILES: [(&str, usize); 28] = [
    ("diagnostics", 35),
    ("diagnostics--copy", 13),
    ("host_bindings", 39),
    ("project_deferred", 1),
    ("project_errors", 1),
    ("project_inheritance", 1),
    ("project_injection", 1),
    ("project_modules", 1),
    ("project_order", 1),
    ("project_places", 1),
    ("project_references", 1),
    ("project_references--copy", 1),
    ("project_resources", 1),
    ("project_resources--copy", 1),
    ("project_selectorless", 1),
    ("project_selectorless_errors", 1),
    ("project_standalone", 1),
    ("project_standalone--copy", 1),
    ("project_transforms", 1),
    ("project_transforms--copy", 1),
    ("project_typings", 1),
    ("project_typings--copy", 1),
    ("signals", 32),
    ("signals--copy", 13),
    ("type_check_block", 52),
    ("type_check_block--copy", 4),
    ("type_constructor", 21),
    ("type_constructor--copy", 9),
];

/// The documentation of the version that the specs run.
pub const DOC_PAGE_BASE_URL: &str = "https://next.angular.dev";

/// What a check file or source file is compared by.
struct Texts {
    updates: Vec<(String, String)>,
    genesis: String,
}

/// The golden files, read one after the other.
fn recordings() -> impl Iterator<Item = (String, ContextFile)> {
    let directory = golden::directory(env!("CARGO_MANIFEST_DIR"), "contexts");
    let directory = match std::env::var_os("ORACLE_GOLDEN") {
        Some(_) => directory,
        None => directory.join("contexts"),
    };
    compare::files(&directory, &FILES).into_iter().map(move |(file, count)| {
        let recorded: ContextFile = golden::read(&directory.join(format!("{file}.json")));
        compare::check_count(&file, count, recorded.count, recorded.cases.len());
        (file, recorded)
    })
}

#[test]
fn check_files_are_those_of_ngtsc() {
    let (mut texts, mut genesis) = (Comparison::default(), Comparison::default());
    for (file, recorded) in recordings() {
        for case in &recorded.cases {
            compare_case(&file, case, &mut texts, &mut genesis);
        }
    }
    texts.finish("texts of check files and edited sources");
    genesis.finish("diagnostics of check files");
}

/// The errors of the templates' parser, which upstream takes from another parse than the nodes. The
/// place at the end of a message needs the file, and is compared in `projects`.
#[test]
fn templates_have_the_errors_of_ngtsc() {
    let mut comparison = Comparison::default();
    let mut allocator = Allocator::default();
    for (file, recorded) in recordings() {
        for case in recorded.cases.iter().filter(|case| !matches!(case.mode, Mode::File)) {
            let options = |it: &golden::Template| Options {
                enable_selectorless: it.options.selectorless,
                ..Options::default()
            };
            for (template, call) in
                case.calls.iter().filter_map(|call| Some((call.template.as_ref()?, call)))
            {
                allocator.reset();
                let line =
                    |message: &str, start: u32, end: u32| format!("{start}..{end} {message}\n");
                let expected = call.parse_errors.iter();
                let expected = expected.map(|(message, start, end)| {
                    let place =
                        message.starts_with("Parser Error: ").then(|| message.rfind(" in "));
                    line(&message[..place.flatten().unwrap_or(message.len())], *start, *end)
                });
                comparison.case(&file, &case.name, &expected.collect::<String>(), || {
                    let raw = &*template.text;
                    let text = if template.literal {
                        TemplateText::Literal { raw, start: template.start }
                    } else {
                        TemplateText::Whole(raw)
                    };
                    let parsed = parse_template(
                        text,
                        call.preserve_whitespaces,
                        None,
                        &options(template),
                        &allocator,
                    );
                    let errors = parsed.errors.iter();
                    errors.map(|it| line(&it.message, it.span.start, it.span.end)).collect()
                });
            }
        }
    }
    comparison.finish("errors of templates");
}

/// Compares each file of a case, and the list of the files.
fn compare_case(file: &str, case: &Case, texts: &mut Comparison, genesis: &mut Comparison) {
    let mut actual = None;
    let mut error = "";
    texts.case(file, &format!("{}: the files", case.name), &names(&case.updates), || {
        let made = run(case);
        let names = names(&made.updates);
        actual = Some(made);
        names
    });
    if actual.is_none() {
        error = "the case has panicked";
    }
    for (index, (path, expected)) in case.updates.iter().enumerate() {
        texts.case(file, &format!("{}: {path}", case.name), expected, || {
            let actual = actual.as_ref().expect(error);
            actual.updates.get(index).map(|(_, text)| text.clone()).unwrap_or_default()
        });
    }
    if !matches!(case.mode, Mode::File) {
        genesis.case(file, &case.name, &expected_genesis(case), || actual.expect(error).genesis);
    }
}

fn names(updates: &[(String, String)]) -> String {
    updates.iter().flat_map(|(path, _)| [path, "\n"]).collect()
}

/// Makes the files of a case.
fn run(case: &Case) -> Texts {
    let allocator = &Allocator::default();
    let records = case.records();
    let flat = records.flat_directives();
    let emitter = &RecordedEmitter(&records);
    let config = &TypeCheckingConfig::from(case.config);
    let services = Services { config, emitter, doc_page_base_url: DOC_PAGE_BASE_URL, allocator };

    // What a class is checked with has to be there before the context is.
    let hosts: Vec<_> =
        case.calls.iter().map(|call| call.host.as_ref().map(HostFile::new)).collect();
    let elements: Vec<_> = case
        .calls
        .iter()
        .zip(&hosts)
        .map(|(call, file)| file.as_ref()?.element(call.host.as_ref()?, allocator))
        .collect();
    let templates: Vec<_> =
        case.calls.iter().map(|call| Some(call.template.as_ref()?.parse(allocator))).collect();
    let scopes: Vec<_> = (0..case.calls.len()).map(|call| records.scope(call, &flat)).collect();
    let bound: Vec<_> = scopes
        .iter()
        .zip(&templates)
        .zip(&elements)
        .map(|((scope, template), element)| {
            let binder = R3TargetBinder {
                directives: &scope.metas,
                directive_matcher: scope.matcher.as_ref(),
                foreign_component_matcher: scope.foreign_matcher.as_ref(),
                changes: Changes::NEWEST,
            };
            let host = element.as_ref().map(|node| HostTarget {
                node,
                directives: scope.directives_on_host.clone().unwrap_or_default(),
            });
            let template = template.as_ref().map(|(nodes, _)| *nodes);
            // A call for a type constructor has neither.
            let template = template.or(element.is_none().then_some(&[]));
            binder.bind(Target { template, host }).unwrap()
        })
        .collect();
    let conversions: Vec<_> = bound.iter().map(Conversions::of).collect();
    let no_offsets = OffsetMap::default();
    let mut ids = Ids::default();
    let classes: Vec<_> = case
        .calls
        .iter()
        .enumerate()
        .map(|(index, call)| CheckedClass {
            reference: records.reference(call),
            id: TypeCheckId(match case.mode {
                // `tcb()` in upstream's `typecheck/testing`.
                Mode::File => "tcb",
                _ => allocator.alloc_str(&ids.of(records.reference(call).class)),
            }),
            scope: &scopes[index],
            bound_target: &bound[index],
            conversions: &conversions[index],
            is_standalone: call.is_standalone,
            preserve_whitespaces: call.preserve_whitespaces,
            template_text: allocator.alloc_str(&template_text(call)),
            template_offsets: templates[index].as_ref().map_or(&no_offsets, |(_, map)| map),
            host_offsets: hosts[index].as_ref().map_or(&no_offsets, |file| &file.offsets),
        })
        .collect();

    let mode = match case.mode {
        Mode::Inline => InliningMode::InlineOps,
        Mode::Error => InliningMode::Error,
        Mode::Copy => InliningMode::CopySourceToTcb,
        Mode::File => return run_file(services, case, &classes),
    };
    let mut context = TypeCheckContext::new(services, mode);
    for (call, class) in case.calls.iter().zip(&classes) {
        let Some(type_ctor) = &call.type_ctor else {
            context.add_directive(class);
            continue;
        };
        let inputs = type_ctor.inputs.iter().map(|input| TcbInputMapping {
            binding: input.binding(),
            required: false,
            transform_type: input.transform_type(),
        });
        let inputs = ClassPropertyMapping::new(inputs);
        let class = class.reference.class;
        let coerced = strs(&type_ctor.coerced_input_fields);
        context.add_inline_type_ctor(class.file, class, inputs, coerced);
    }
    let output = context.finalize();
    let sources = output.sources.into_iter();
    let sources = sources.map(|(file, text)| (emitter.path(file).to_string(), text));
    let genesis = output.files.iter().map(|file| {
        format!("{}\n{}", file.path, describe_genesis(file, |file| emitter.path(file)))
    });
    let genesis = genesis.collect();
    let files = output.files.into_iter().map(|file| {
        assert_eq!(file.error, None);
        (file.path, file.text)
    });
    Texts { updates: sources.chain(files).collect(), genesis }
}

/// Makes a check file without a context.
fn run_file<'t>(
    services: Services<'t, 't>,
    case: &Case,
    classes: &'t [CheckedClass<'t, '_, 't>],
) -> Texts {
    let (mut dom, mut oob) = (Vec::new(), Vec::new());
    let mut file = TypeCheckFile::new(services, FileId(0), false);
    for class in classes {
        let mut dom =
            RegistryDomSchemaChecker { diagnostics: &mut dom, block: 0, changes: Changes::NEWEST };
        let mut oob = OutOfBandDiagnosticRecorderImpl::new(
            &mut oob,
            0,
            class,
            DOC_PAGE_BASE_URL,
            Changes::NEWEST,
        );
        let behavior = TcbGenericContextBehavior::UseEmitter;
        file.add_type_check_block(class, &mut dom, &mut oob, behavior).unwrap();
    }
    Texts { updates: vec![(case.updates[0].0.clone(), file.render())], genesis: String::new() }
}

/// The text that the spans of the nodes are for.
fn template_text(call: &Call) -> String {
    match &call.template {
        Some(template) if template.literal => {
            OffsetMap::of_literal(&template.text, template.start).unwrap().0
        }
        Some(template) => template.text.clone(),
        None => String::new(),
    }
}

/// `DirectiveSourceManager.getTypeCheckId`
#[derive(Default)]
struct Ids {
    known: FxHashMap<ClassId, String>,
    next: FxHashMap<FileId, u32>,
}

impl Ids {
    fn of(&mut self, class: ClassId) -> String {
        let next = self.next.entry(class.file).or_default();
        let id = self.known.entry(class).or_insert_with(|| {
            *next += 1;
            format!("tcb{next}")
        });
        id.clone()
    }
}

pub fn expected_genesis(case: &Case) -> String {
    let mut out = String::new();
    for (path, diagnostics) in &case.genesis {
        writeln!(out, "{path}").unwrap();
        for it in diagnostics {
            let place = if it.is_in_class { " in the class" } else { "" };
            let (id, code, category, (start, end)) = (&it.id, it.code, it.category, it.span);
            writeln!(out, "{id} {category} {code} {start}..{end}{place} {}", it.message).unwrap();
            for related in &it.related {
                let (file, (start, end)) = (related.file.as_deref().unwrap_or("-"), related.span);
                writeln!(out, "  {file} {start}..{end} {}", related.text).unwrap();
            }
        }
    }
    out
}

/// Writes the diagnostics of a check file as [`expected_genesis`] does. `path` names a file.
pub fn describe_genesis<'r>(file: &CheckFile, path: impl Fn(FileId) -> &'r str) -> String {
    let mut out = String::new();
    for Diagnostic { block, code, category, message, source, span, related } in &file.genesis {
        let id = &file.blocks[*block as usize].id;
        let category = match category {
            Category::Warning => 0,
            Category::Error => 1,
            Category::Suggestion => 2,
        };
        let code = format!("-99{}", *code as u32);
        let place = if *source == Source::Class { " in the class" } else { "" };
        let (start, end) = (span.start, span.end);
        writeln!(out, "{id} {category} {code} {start}..{end}{place} {message}").unwrap();
        for related in related {
            let file = match related.file {
                None => "-",
                Some(RelatedFile::Source) => path(file.source),
                Some(RelatedFile::File(file)) => path(file),
            };
            let (start, end) = (related.span.start, related.span.end);
            writeln!(out, "  {file} {start}..{end} {}", related.text).unwrap();
        }
    }
    out
}
