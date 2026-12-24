//! Reads the record of a declaration file.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/metadata/src/dts.ts` and the
//! readers of types in `metadata/src/util.ts`.
//!
//! [`read_file`] reads the names, exports and constants of the file, and
//! [`read_type_check_members`](crate::sources::members::read_type_check_members) the members that
//! type checking looks at. This module reads the types of the static members `ɵcmp`, `ɵdir`, `ɵpipe`
//! and `ɵmod`, and that of `ngAcceptInputType_*`.

use oxc_allocator::Allocator;
use oxc_ast::ast::Class;

use crate::options::Options;
use crate::parsed::ParsedFile;
use crate::record::{ClassRecord, FileRecord};
use crate::sources::declarations::read_file;

/// Reads a declaration file.
pub fn read_typings(
    path: &str,
    text: &str,
    _options: &Options,
    allocator: &Allocator,
) -> FileRecord {
    let Some(file) = ParsedFile::parse(path, text, allocator) else {
        return FileRecord { is_declaration_file: true, ..FileRecord::default() };
    };
    read_file(&file, true, |class, record| read_definitions(&file, class, record))
}

/// Reads the metadata of a class from its static members.
///
/// Not ported yet: it reads nothing.
fn read_definitions(_file: &ParsedFile<'_>, _class: &Class<'_>, _record: &mut ClassRecord) {}
