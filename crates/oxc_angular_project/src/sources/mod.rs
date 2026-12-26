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
//! | `ambient`           | `declare module` and `declare global` blocks                       |
//! | [`declarations`]    | imports, exports, constants, functions and classes of a file       |
//! | [`names`]           | what the names in a file are bound to                              |
//! | [`values`]          | expressions as [`Value`](crate::record::Value)s                    |
//! | [`decorators`]      | the metadata of the decorated classes                              |
//! | [`members`]         | guards, coerced and restricted fields, public methods              |
//! | `complete`          | classes that are computed with values of other files               |
//! | `explain`           | why an expression cannot be evaluated, for an error                |
//! | `json`              | the names that a JSON file has for others                          |
//! | [`injection`]       | the types that the constructors inject by                          |
//! | [`resources`]       | the files of a component that are not there                        |
//! | `template`          | the `<ng-content>`s of a template, and the names it uses           |
//! | [`types`]           | type parameters and the types of transforms, printed               |
//! | [`host_bindings`]   | `host`, `@HostBinding` and `@HostListener`                         |

use oxc_allocator::Allocator;

use crate::options::Options;
use crate::parsed::ParsedFile;
use crate::record::{FileRecord, TemplateRecord};

use declarations::read_names;
use decorators::MetadataReader;
use names::Names;
use values::Interpreter;

pub use complete::complete_class;
pub(crate) use complete::lacks_core;

mod again;
pub(crate) mod ambient;
mod complete;
pub mod declarations;
pub mod decorators;
pub(crate) mod explain;
pub mod host_bindings;
pub mod injection;
mod json;
pub mod members;
pub mod names;
pub mod resources;
mod template;
pub(crate) mod transforms;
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
    let names = Names::new(&file, false);
    let values = Interpreter::new(&names, options.angular_version);
    let reader = MetadataReader::new(&values, options, allocator, None);
    read_names(&values, |class, record| {
        if let Some(index) = names.class(class) {
            reader.read(index, record);
        }
    })
}

/// Reads a JSON file.
pub fn read_json(text: &str, allocator: &Allocator) -> FileRecord {
    json::read(text, allocator)
}

/// Reads a template that is in a file of its own.
///
/// `preserveWhitespaces` and `interpolation` of the component are not known here. The first decides
/// nothing of the record, and the second only where the text of an interpolation has tags.
pub fn read_template(text: &str, options: &Options, allocator: &Allocator) -> TemplateRecord {
    template::read(text, options.preserve_whitespaces, None, options, allocator)
}
