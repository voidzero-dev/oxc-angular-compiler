//! Create i18n contexts phase.
//!
//! Create one helper context op per i18n block (including generated descending blocks).
//!
//! Also, if an ICU exists inside an i18n block that also contains other localizable content
//! (such as string), create an additional helper context op for the ICU.
//!
//! These context ops are later used for generating i18n messages. (Although we generate at
//! least one context op per nested view, we will collect them up the tree later, to generate
//! a top-level message.)
//!
//! Ported from Angular's `template/pipeline/src/phases/create_i18n_contexts.ts`.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::ir::enums::I18nContextKind;
use crate::ir::ops::{CreateOp, CreateOpBase, I18nContextOp, UpdateOp, XrefId};
use crate::pipeline::compilation::ComponentCompilationJob;

/// Creates i18n context ops for i18n message generation.
pub fn create_i18n_contexts(job: &mut ComponentCompilationJob<'_>) {
    let allocator = job.allocator;

    // Phase 1: Create i18n context ops for i18n attrs.
    // For attributes with i18n messages, we create an I18nContext op.
    //
    // The dedup key is the i18n message's instance_id (u32), matching Angular TS where
    // the Map key is the i18n.Message object reference (object identity).
    let mut attr_context_by_message: FxHashMap<u32, XrefId> = FxHashMap::default();
    let view_xrefs_for_attrs: Vec<XrefId> =
        std::iter::once(job.root.xref).chain(job.views.keys().copied()).collect();

    // Collect the messages of the attribute ops, each with the view the op is in
    let mut attr_messages: Vec<(XrefId, u32)> = Vec::new();

    for view_xref in &view_xrefs_for_attrs {
        let view = if view_xref.0 == 0 { Some(&job.root) } else { job.view(*view_xref) };

        if let Some(view) = view {
            // Check CreateOps (ExtractedAttribute)
            for op in view.create.iter() {
                if let CreateOp::ExtractedAttribute(attr_op) = op {
                    attr_messages.extend(attr_op.i18n_message.map(|message| (*view_xref, message)));
                }
            }

            // Check UpdateOps (Property, Attribute)
            for op in view.update.iter() {
                let message = match op {
                    UpdateOp::Property(prop_op) => prop_op.i18n_message,
                    UpdateOp::Attribute(attr_op) => attr_op.i18n_message,
                    _ => None,
                };
                attr_messages.extend(message.map(|message| (*view_xref, message)));
            }
        }
    }

    // Create I18nContext ops keyed by i18n message instance_id.
    //
    // This matches TypeScript's behavior where `attrContextByMessage` uses the i18n.Message
    // object as the key. In TypeScript, when an attribute is copied (e.g., from element to
    // conditional via ingestControlFlowInsertionPoint), both uses share the same i18n.Message
    // object reference, so they get the same context.
    //
    // We use the instance_id as the key. Since the instance_id is assigned during parsing
    // and survives Rust moves/copies, attributes from the same source share the same
    // instance_id and get the same context here.
    for (view_xref, message) in attr_messages {
        // Skip if we've already created a context for this message instance_id
        if attr_context_by_message.contains_key(&message) {
            continue;
        }

        let context_xref = job.allocate_xref_id();
        let context_op = CreateOp::I18nContext(I18nContextOp {
            base: CreateOpBase::default(),
            xref: context_xref,
            context_kind: I18nContextKind::Attr,
            i18n_block: None, // Attribute contexts don't have an i18n block
            params: oxc_allocator::HashMap::new_in(&allocator),
            postprocessing_params: oxc_allocator::HashMap::new_in(&allocator),
            icu_placeholder_literals: oxc_allocator::HashMap::new_in(&allocator),
            message: Some(message),
        });

        // Add context op to the view
        if view_xref.0 == 0 {
            job.root.create.push(context_op);
        } else if let Some(view) = job.view_mut(view_xref) {
            view.create.push(context_op);
        }

        attr_context_by_message.insert(message, context_xref);
    }

    // Assign contexts to the attribute ops using the message-based map
    if !attr_context_by_message.is_empty() {
        let context_of =
            |message: Option<u32>| message.and_then(|m| attr_context_by_message.get(&m).copied());
        for view in job.all_views_mut() {
            for op in view.create.iter_mut() {
                if let CreateOp::ExtractedAttribute(attr_op) = op
                    && let Some(context) = context_of(attr_op.i18n_message)
                {
                    attr_op.i18n_context = Some(context);
                }
            }
            for op in view.update.iter_mut() {
                match op {
                    UpdateOp::Property(prop_op) => {
                        if let Some(context) = context_of(prop_op.i18n_message) {
                            prop_op.i18n_context = Some(context);
                        }
                    }
                    UpdateOp::Attribute(attr_op) => {
                        if let Some(context) = context_of(attr_op.i18n_message) {
                            attr_op.i18n_context = Some(context);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // Phase 2: Create i18n context ops for root i18n blocks.
    // A root i18n block is one where xref == root (or root is None).
    let mut block_context_by_i18n_block: FxHashMap<XrefId, XrefId> = FxHashMap::default();

    // First pass: collect root i18n blocks and create contexts for them
    let mut root_i18n_blocks: Vec<(XrefId, XrefId, Option<u32>)> = Vec::new(); // (view_xref, i18n_xref, message_instance_id)

    // Collect from root view
    {
        let root_xref = job.root.xref;
        for op in job.root.create.iter() {
            if let CreateOp::I18nStart(i18n_op) = op {
                // A root i18n block has root == None or root == Some(xref)
                let is_root = i18n_op.root.is_none() || i18n_op.root == Some(i18n_op.xref);
                if is_root {
                    root_i18n_blocks.push((root_xref, i18n_op.xref, i18n_op.message));
                }
            }
        }
    }

    // Collect from other views
    let view_xrefs: Vec<XrefId> = job.views.keys().copied().collect();
    for view_xref in &view_xrefs {
        if let Some(view) = job.view(*view_xref) {
            for op in view.create.iter() {
                if let CreateOp::I18nStart(i18n_op) = op {
                    let is_root = i18n_op.root.is_none() || i18n_op.root == Some(i18n_op.xref);
                    if is_root {
                        root_i18n_blocks.push((*view_xref, i18n_op.xref, i18n_op.message));
                    }
                }
            }
        }
    }

    // Create I18nContext ops for root i18n blocks
    for (view_xref, i18n_xref, message) in root_i18n_blocks {
        let context_xref = job.allocate_xref_id();

        let context_op = CreateOp::I18nContext(I18nContextOp {
            base: CreateOpBase::default(),
            xref: context_xref,
            context_kind: I18nContextKind::RootI18n,
            i18n_block: Some(i18n_xref),
            params: oxc_allocator::HashMap::new_in(&allocator),
            postprocessing_params: oxc_allocator::HashMap::new_in(&allocator),
            icu_placeholder_literals: oxc_allocator::HashMap::new_in(&allocator),
            message,
        });

        // Add context op to the view
        if view_xref.0 == 0 {
            job.root.create.push(context_op);
        } else if let Some(view) = job.view_mut(view_xref) {
            view.create.push(context_op);
        }

        block_context_by_i18n_block.insert(i18n_xref, context_xref);
    }

    // Phase 3: Assign i18n contexts for child i18n blocks.
    // These don't need their own context, they inherit from their root i18n block.
    let mut child_i18n_blocks: Vec<(XrefId, XrefId)> = Vec::new(); // (i18n_xref, root_xref)

    // Collect from root view
    for op in job.root.create.iter() {
        if let CreateOp::I18nStart(i18n_op) = op {
            if let Some(root) = i18n_op.root {
                if root != i18n_op.xref {
                    child_i18n_blocks.push((i18n_op.xref, root));
                }
            }
        }
    }

    // Collect from other views
    for view_xref in &view_xrefs {
        if let Some(view) = job.view(*view_xref) {
            for op in view.create.iter() {
                if let CreateOp::I18nStart(i18n_op) = op {
                    if let Some(root) = i18n_op.root {
                        if root != i18n_op.xref {
                            child_i18n_blocks.push((i18n_op.xref, root));
                        }
                    }
                }
            }
        }
    }

    // Assign contexts to child i18n blocks
    for (i18n_xref, root_xref) in child_i18n_blocks {
        if let Some(&root_context) = block_context_by_i18n_block.get(&root_xref) {
            block_context_by_i18n_block.insert(i18n_xref, root_context);
        }
    }

    // Update the I18nStart ops to reference their contexts
    if !block_context_by_i18n_block.is_empty() {
        for view in job.all_views_mut() {
            for op in view.create.iter_mut() {
                if let CreateOp::I18nStart(i18n_op) = op
                    && let Some(&context) = block_context_by_i18n_block.get(&i18n_op.xref)
                {
                    i18n_op.context = Some(context);
                }
            }
        }
    }

    // Phase 4: Create or assign i18n contexts for ICUs.
    create_icu_contexts_for_view(job, job.root.xref);

    for view_xref in view_xrefs {
        create_icu_contexts_for_view(job, view_xref);
    }
}

/// Creates ICU contexts for a single view.
fn create_icu_contexts_for_view(job: &mut ComponentCompilationJob<'_>, view_xref: XrefId) {
    let allocator = job.allocator;

    // Collect ICU info: (icu_xref, icu_message_id, current_i18n_root, current_i18n_message_id, current_i18n_context)
    let mut icu_info: Vec<(XrefId, Option<u32>, XrefId, Option<u32>, Option<XrefId>)> = Vec::new();

    {
        let view = if view_xref.0 == 0 { Some(&job.root) } else { job.view(view_xref) };

        if let Some(view) = view {
            let mut current_i18n: Option<(XrefId, Option<u32>, Option<XrefId>)> = None; // (root, message_instance_id, context)

            for op in view.create.iter() {
                match op {
                    CreateOp::I18nStart(i18n_op) => {
                        let root = i18n_op.root.unwrap_or(i18n_op.xref);
                        current_i18n = Some((root, i18n_op.message, i18n_op.context));
                    }
                    CreateOp::I18nEnd(_) => {
                        current_i18n = None;
                    }
                    CreateOp::IcuStart(icu_op) => {
                        if let Some((i18n_root, i18n_message, i18n_context)) = current_i18n {
                            icu_info.push((
                                icu_op.xref,
                                icu_op.message,
                                i18n_root,
                                i18n_message,
                                i18n_context,
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    if icu_info.is_empty() {
        return;
    }

    let mut icu_contexts: FxHashMap<XrefId, XrefId> = FxHashMap::default(); // icu xref -> context xref
    let mut contexts_of_icus: FxHashSet<XrefId> = FxHashSet::default();
    let mut new_contexts: Vec<CreateOp<'_>> = Vec::new();

    // Process ICUs
    for (icu_xref, icu_message, i18n_root, i18n_message, i18n_context) in icu_info {
        // Check if ICU message is different from parent i18n message
        let icu_is_sub_message = icu_message != i18n_message;

        if icu_is_sub_message {
            // This ICU is a sub-message inside its parent i18n block message.
            // We need to give it its own context.
            let context_xref = job.allocate_xref_id();
            new_contexts.push(CreateOp::I18nContext(I18nContextOp {
                base: CreateOpBase::default(),
                xref: context_xref,
                context_kind: I18nContextKind::Icu,
                i18n_block: Some(i18n_root),
                params: oxc_allocator::HashMap::new_in(&allocator),
                postprocessing_params: oxc_allocator::HashMap::new_in(&allocator),
                icu_placeholder_literals: oxc_allocator::HashMap::new_in(&allocator),
                message: icu_message,
            }));
            icu_contexts.insert(icu_xref, context_xref);
        } else if let Some(context_xref) = i18n_context {
            // This ICU is the only translatable content in its parent i18n block.
            // We need to convert the parent's context into an ICU context.
            icu_contexts.insert(icu_xref, context_xref);
            contexts_of_icus.insert(context_xref);
        }
    }

    let view = if view_xref.0 == 0 { Some(&mut job.root) } else { job.view_mut(view_xref) };
    let Some(view) = view else { return };

    // Add the context ops to the view
    for context_op in new_contexts {
        view.create.push(context_op);
    }

    // Update the IcuStart ops to reference their contexts, and the kind of the parents' contexts
    for op in view.create.iter_mut() {
        match op {
            CreateOp::IcuStart(icu_op) => {
                if let Some(&context_xref) = icu_contexts.get(&icu_op.xref) {
                    icu_op.context = Some(context_xref);
                }
            }
            CreateOp::I18nContext(ctx_op) if contexts_of_icus.contains(&ctx_op.xref) => {
                ctx_op.context_kind = I18nContextKind::Icu;
            }
            _ => {}
        }
    }
}
