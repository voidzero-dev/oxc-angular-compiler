//! Checks the text of the generated blocks, and what the generator asks and tells its callers.

use std::fmt::Write;

use oxc_allocator::Allocator;
use oxc_angular_binder::dom_element_schema::SchemaMetadata;
use oxc_angular_binder::offsets::OffsetMap;
use oxc_angular_binder::t2_api::DirectiveId;
use oxc_angular_binder::t2_binder::R3BoundTarget;
use oxc_angular_tcb::api::{
    TcbComponentMetadata, TcbEnvironment, TcbPipeMetadata, TcbTypeCheckBlockMetadata, TypeCheckId,
};
use oxc_angular_tcb::type_check_block::generate_type_check_block;
use rustc_hash::FxHashMap;

use crate::environment::{ConvertedDirective, Environment};
use crate::golden::{BlockCase, BlockFile, GOLDEN, strs, type_parameters};
use crate::host_elements::HostFile;
use crate::out_of_band::{OutOfBandCalls, SchemaCalls, schema_name};
use crate::support::compare::Comparison;
use crate::support::describe::{self, Printer};

/// What a case compares, as one text: the block, and the calls that upstream's generator makes.
fn result(
    text: &str,
    changes: &[String],
    schema_calls: &[serde_json::Value],
    out_of_band: &[serde_json::Value],
) -> String {
    let mut result = format!("{text}\n");
    for change in changes {
        writeln!(result, "changes the environment: {change}").unwrap();
    }
    for call in schema_calls {
        writeln!(result, "schema: {call}").unwrap();
    }
    for call in out_of_band {
        writeln!(result, "out of band: {call}").unwrap();
    }
    result
}

fn generate<'t>(
    case: &'t BlockCase,
    file: &'t BlockFile,
    bound: &'t R3BoundTarget<'t, '_>,
    template_offsets: &'t OffsetMap,
    host_offsets: &'t OffsetMap,
) -> String {
    let converted = case.tcb_directives.iter().map(|(name, index)| (name.as_str(), *index));
    let converted: FxHashMap<&str, usize> = converted.collect();
    let directives: Vec<_> = bound
        .directive_ids()
        .map(|id| {
            let name = describe::directive_name(bound, id);
            let index = converted.get(name.as_str());
            let metadata =
                index.map(|&index| file.tcb_directives[index].metadata(id, bound.directive(id)));
            ConvertedDirective { name, metadata }
        })
        .collect();
    let pipes = case.pipes.iter().map(|pipe| {
        let metadata = TcbPipeMetadata {
            name: &pipe.name,
            reference: pipe.r#ref.metadata(),
            is_explicitly_deferred: pipe.is_explicitly_deferred,
            deferred_blocks: pipe.deferred_blocks.as_deref().map(strs),
        };
        (pipe.name.as_str(), metadata)
    });
    let pipes: FxHashMap<_, _> = pipes.collect();
    let schemas = case.schemas.iter().map(|name| {
        [SchemaMetadata::CustomElements, SchemaMetadata::NoErrors]
            .into_iter()
            .find(|&schema| schema_name(schema) == name)
            .unwrap()
    });
    let schemas: Vec<_> = schemas.collect();
    let component = TcbComponentMetadata {
        reference: case.component.r#ref.metadata(),
        type_parameters: type_parameters(&case.component.type_parameters),
        type_arguments: (!case.component.type_arguments.is_empty())
            .then(|| strs(&case.component.type_arguments)),
    };
    let meta = TcbTypeCheckBlockMetadata {
        id: TypeCheckId(&case.id),
        bound_target: bound,
        pipes: Some(&pipes),
        schemas: &schemas,
        is_standalone: case.is_standalone,
        preserve_whitespaces: case.preserve_whitespaces,
        template_offsets,
        host_offsets,
    };

    let config = file.configs[case.config].into();
    let mut env = Environment::new(config, &case.env, &directives);
    for &id in &case.target.host_directives {
        env.directive(DirectiveId(id));
    }
    env.changes.clear();
    let mut schema_calls = SchemaCalls { calls: Vec::new(), host_offsets };
    let mut out_of_band = OutOfBandCalls {
        calls: Vec::new(),
        printer: Printer { offsets: template_offsets },
        directives: &directives,
    };
    let mut text = String::new();
    generate_type_check_block(
        &mut env,
        &component,
        &case.function,
        &meta,
        &mut schema_calls,
        &mut out_of_band,
        &mut text,
    );
    result(&text, &env.changes, &schema_calls.calls, &out_of_band.calls)
}

#[test]
fn generates_the_text_of_upstream() {
    let mut comparison = Comparison::default();
    let mut allocator = Allocator::default();
    for (name, file) in GOLDEN.iter() {
        for case in &file.cases {
            allocator.reset();
            let expected =
                result(&case.text, &case.env.changes, &case.schema_calls, &case.out_of_band);
            comparison.case(name, &case.name, &expected, || {
                let host = case.target.host.as_ref().map(|host| {
                    let file = HostFile::new(host);
                    let element = file.element(host, &allocator);
                    (element.expect("upstream made an element"), file.offsets)
                });
                let (host, host_offsets) = host.unzip();
                let host_offsets = host_offsets.unwrap_or_default();
                case.target.with_bound(
                    &file.directives,
                    host.as_ref(),
                    &allocator,
                    |bound, offsets| generate(case, file, bound, offsets, &host_offsets),
                )
            });
        }
    }
    comparison.finish("type-check blocks");
}
