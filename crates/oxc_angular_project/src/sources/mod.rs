//! Reads the record of a source file.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/annotations/{common,component,
//! directive,ng_module}/src/*.ts`, as far as they read metadata, and `metadata/src/util.ts`.
//!
//! The readers of the decorators are those of `oxc_angular_compiler`: this module gives them the
//! classes of a file and turns what they return into a record that owns its texts.
//!
//! | module              | what                                                               |
//! | ------------------- | ------------------------------------------------------------------ |
//! | [`declarations`]    | imports, exports, constants, functions and classes of a file       |
//! | [`names`]           | what the names in a file are bound to                              |
//! | [`values`]          | the evaluator's values as [`Value`](crate::record::Value)s         |
//! | [`decorators`]      | the metadata of the decorated classes                              |
//! | [`members`]         | guards, coerced and restricted fields, public methods              |
//! | [`types`]           | type parameters and the types of transforms, printed               |
//! | [`host_bindings`]   | `host`, `@HostBinding` and `@HostListener`                         |

use oxc_allocator::Allocator;

use crate::ids::ClassId;
use crate::options::Options;
use crate::parsed::ParsedFile;
use crate::project::Project;
use crate::record::{ClassRecord, FileRecord, TemplateRecord};

use declarations::read_file;

pub mod declarations;
pub mod decorators;
pub mod host_bindings;
pub mod members;
pub mod names;
pub mod types;
pub mod values;

/// Reads a source file.
///
/// The caller resets the allocator: nothing of it is in the record. A file with syntax errors has a
/// record of what could be parsed, as TypeScript has a tree of it.
pub fn read_source(path: &str, text: &str, options: &Options, allocator: &Allocator) -> FileRecord {
    let Some(file) = ParsedFile::parse(path, text, allocator) else {
        return FileRecord::default();
    };
    read_file(&file, false, |class, record| {
        decorators::read_decorators(&file, options, class, record);
    })
}

/// Reads a template that is in a file of its own.
///
/// Not ported yet: it has no `<ng-content>`.
pub fn read_template(_text: &str, _options: &Options, _allocator: &Allocator) -> TemplateRecord {
    TemplateRecord::default()
}

/// Reads a class again whose metadata is computed with values of other files
/// ([`ClassRecord::is_pending`]).
///
/// The text of the file is read again and the class evaluated with an `ImportValueResolver` that
/// looks imported names up in the project. Look up declarations there, not
/// [`Project::class`]: two files can depend on each other.
///
/// Not ported yet: it returns the class as it is.
pub fn complete_class(project: &Project, class: ClassId) -> ClassRecord {
    project.incomplete_class(class).clone()
}
