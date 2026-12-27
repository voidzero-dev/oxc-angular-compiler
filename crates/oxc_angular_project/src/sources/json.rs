//! Reads a JSON file that is imported (`resolveJsonModule`).
//!
//! Owner: sources. Ported from what TypeScript's checker says of one to
//! `src/ngtsc/reflection/src/typescript.ts` and `partial_evaluator/src/interpreter.ts` of
//! `@angular/compiler-cli`.
//!
//! | what a file imports                         | what it is for ngtsc                             |
//! | ------------------------------------------- | ------------------------------------------------ |
//! | `import { x }`, `export { x } from`         | a reference to the property, whatever its value  |
//! | `import * as x`, `import x`, `export * as x` | nothing that is known: the file is no module    |
//! | a name that is no property                  | nothing that is there                            |
//! | `export * from`                             | none of the names                                |

use oxc_allocator::Allocator;
use oxc_ast::ast::{Expression, ObjectPropertyKind, PropertyKey};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType};

use crate::parsed::Units;
use crate::record::{Declaration, DeclarationKind, Export, ExportTarget, FileRecord, Name, Place};

/// Reads a JSON file.
pub fn read(text: &str, allocator: &Allocator) -> FileRecord {
    let source = SourceType::mjs();
    let value = Parser::new(allocator, text, source).parse_expression();
    let properties = match &value {
        Ok(Expression::ObjectExpression(object)) => object.properties.as_slice(),
        // It exports no name, whatever else it has.
        _ => &[],
    };
    let units = Units::new(text, allocator);
    let place = |start, end| Place::new(units.at(start), units.at(end));
    let properties = properties.iter().filter_map(|property| {
        let ObjectPropertyKind::ObjectProperty(property) = property else { return None };
        let place = place(property.span.start, property.span.end);
        let name = match &property.key {
            PropertyKey::StaticIdentifier(id) => id.name.as_str(),
            PropertyKey::StaticStringLiteral(text) => text.value.as_str()?,
            _ => return None,
        };
        Some(Declaration { name: Name::from(name), kind: DeclarationKind::Property(place) })
    });
    let mut declarations: Vec<Declaration> = properties.collect();
    // The first one of a name counts.
    declarations.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
    declarations.dedup_by(|a, b| a.name == b.name);
    let names = declarations.iter().map(|declaration| declaration.name.clone());
    let names = names.filter(|name| name != "default");
    let export = |name, target| Export { name, target, is_declaration: false };
    let exports = names.map(|name| export(name.clone(), ExportTarget::Local(name)));
    let whole = export(Name::from("default"), ExportTarget::File);
    let start = value.as_ref().map_or(0, |value| value.span().start);
    let end = u32::try_from(text.len()).unwrap_or(start);
    FileRecord {
        json: Some(place(start, end)),
        is_module: true,
        exports: exports.chain([whole]).collect(),
        declarations: declarations.into(),
        ..FileRecord::default()
    }
}
