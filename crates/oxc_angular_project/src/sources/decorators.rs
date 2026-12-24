//! The metadata of directives, components, pipes and NgModules.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/annotations/component/src/handler.ts`,
//! `directive/src/{handler,shared}.ts`, `src/pipe.ts` and `ng_module/src/handler.ts`: what they
//! register, not what they compile.

use oxc_ast::ast::Class;

use crate::options::Options;
use crate::parsed::ParsedFile;
use crate::record::ClassRecord;

/// Reads the metadata of a class from its decorators and members.
///
/// Not ported yet: it reads nothing.
pub fn read_decorators(
    _file: &ParsedFile<'_>,
    _options: &Options,
    _class: &Class<'_>,
    _record: &mut ClassRecord,
) {
}
