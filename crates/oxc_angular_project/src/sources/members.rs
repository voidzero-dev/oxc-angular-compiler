//! What the members of a class mean for type checking.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/metadata/src/util.ts`
//! (`extractDirectiveTypeCheckMeta`) and `annotations/directive/src/shared.ts` (`isStructural`). The
//! reader of declaration files uses it too: these members are the same there.

use oxc_ast::ast::Class;

use crate::parsed::ParsedFile;
use crate::record::DirectiveRecord;

/// Adds to a directive what its class says about type checking (`DirectiveTypeCheckMeta`).
///
/// These are the template guards, and the fields of
/// [`InheritedMembers`](crate::record::InheritedMembers) next to the inputs and outputs. The inputs
/// are read before.
///
/// Not ported yet: it adds nothing.
pub fn read_type_check_members(
    _file: &ParsedFile<'_>,
    _class: &Class<'_>,
    _directive: &mut DirectiveRecord,
) {
}
