//! The files around the blocks: imports, type constructors, and which text a block goes into.
//!
//! A port of `@angular/compiler-cli`, `src/ngtsc/typecheck/src`, with the same files:
//!
//! | module                         | upstream                         |
//! | ------------------------------ | -------------------------------- |
//! | [`check_file`]                 | `checker.ts` (its data)          |
//! | [`context`]                    | `context.ts`                     |
//! | [`dom`]                        | `dom.ts`                         |
//! | [`environment`]                | `environment.ts`                 |
//! | [`oob`]                        | `oob.ts`                         |
//! | [`reference_emit_environment`] | `reference_emit_environment.ts`  |
//! | [`shim`]                       | `shim.ts`                        |
//! | [`tcb_adapter`]                | `tcb_adapter.ts`                 |
//! | [`tcb_util`]                   | `tcb_util.ts` (a part)           |
//! | [`type_check_file`]            | `type_check_file.ts`             |
//! | [`type_constructor`]           | `type_constructor.ts`            |
//! | [`type_parameter_emitter`]     | `type_parameter_emitter.ts`      |
//!
//! [`import_manager`] is a port of `src/ngtsc/translator/src/import_manager`. [`diagnostics`],
//! [`reference_emitter`] and [`source_file`] stand for what upstream has elsewhere.
//!
//! [`project`] makes the check files of a project, in place of the handlers of
//! `src/ngtsc/annotations`.
//!
//! `source.ts`, `line_mappings.ts` and the rest of `tcb_util.ts` are about diagnostics of
//! TypeScript. They are in `oxc_angular_typecheck`, and so is `getTypeCheckingConfig`, which makes
//! the [`TypeCheckingConfig`](crate::api::TypeCheckingConfig).

pub mod check_file;
pub mod context;
pub mod diagnostics;
pub mod dom;
pub mod environment;
pub mod import_manager;
pub mod oob;
pub mod project;
pub mod reference_emit_environment;
pub mod reference_emitter;
pub mod shim;
pub mod source_file;
pub mod tcb_adapter;
pub mod tcb_util;
pub mod type_check_file;
pub mod type_constructor;
pub mod type_parameter_emitter;
