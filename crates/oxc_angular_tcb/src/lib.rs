//! Type-check blocks: TypeScript code that stands for the bindings of an Angular template.
//!
//! ngtsc checks a template by checking a function that uses the component and its directives the
//! way the template does, with comments that say where in the template each expression is from.
//! This crate writes that function, **byte for byte as ngtsc does**. It needs no type checker.
//!
//! A port of `@angular/compiler`, `src/typecheck/**`, with the same files:
//!
//! | module               | upstream              |
//! | -------------------- | --------------------- |
//! | [`api`]              | `api.ts`              |
//! | [`comments`]         | `comments.ts`         |
//! | [`expression`]       | `expression.ts`       |
//! | [`host_bindings`]    | `host_bindings.ts`    |
//! | [`oob`]              | `oob.ts`              |
//! | [`ops`]              | `ops/*.ts`            |
//! | [`schema`]           | `schema.ts`           |
//! | [`type_check_block`] | `type_check_block.ts` |
//!
//! [`ngtsc`] is what is around it in `@angular/compiler-cli`: the imports and type constructors
//! that a block needs ([`api::TcbEnvironment`]), and the file that it goes into.
//! [`ngtsc::project::CheckFiles`] makes these files for a project.
//!
//! # Offsets
//!
//! The spans of the AST are bytes of the template, those in the generated text UTF-16 units of
//! the file. [`oxc_angular_binder::offsets`] says which method maps which span.

pub mod api;
pub mod comments;
pub mod expression;
pub mod host_bindings;
pub mod ngtsc;
pub mod oob;
pub mod ops;
pub mod schema;
pub mod type_check_block;
