//! The names of a file: what it imports, exports and declares.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/reflection/src/typescript.ts`,
//! where TypeScript's checker answers this.

use oxc_ast::ast::Class;

use crate::parsed::ParsedFile;
use crate::record::{ClassRecord, FileRecord};

/// Reads everything of a file but the metadata of its classes. For that, `read_metadata` gets each
/// class with the record that is made of it, in the order of the text.
///
/// Both kinds of files use it: in a declaration file the constants are read from their types
/// (`declare const LIST: readonly [typeof A]`).
///
/// Not ported yet: the record is empty.
pub fn read_file<'a>(
    file: &ParsedFile<'a>,
    is_declaration_file: bool,
    _read_metadata: impl FnMut(&'a Class<'a>, &mut ClassRecord),
) -> FileRecord {
    let is_module = file.program.source_type.is_module();
    FileRecord { is_declaration_file, is_module, ..FileRecord::default() }
}
