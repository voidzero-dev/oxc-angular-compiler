//! A fingerprint of a component file that ignores its inline template and
//! styles, for the HMR versus full-reload decision.
//!
//! A build tool keeps the fingerprint of each component file it compiled.
//! When the file changes, it takes the fingerprint again: if the two are
//! equal, the edit stayed inside the `template:` / `styles:` values of its
//! components, so an HMR update is enough. Anything else (the class body, an
//! import, another decorator field) changes the fingerprint, and the page
//! has to reload. The fingerprint of each component, of what the first one
//! leaves out of it, tells which of them to update.
//!
//! The fingerprint covers the whole source text with the inside of those
//! values left out. Only the components the compiler compiled are looked at
//! (the caller names them), and only through Angular's own `@Component`, found
//! by its `@angular/core` import like the transform finds it. A value counts
//! only when it is one literal, so `'<p/>' + SUFFIX` or `STYLES` stay in the
//! fingerprint and an edit to them reloads.

use std::hash::{DefaultHasher, Hasher};

use oxc_allocator::Allocator;
use oxc_ast::ast::{Class, Expression, ObjectPropertyKind, PropertyKey};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};

use super::decorator::find_component_decorator;
use crate::directive::{StringConsts, collect_string_consts};
use crate::parser::source_fits;

/// The HMR fingerprint of a component file.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ComponentHmrFingerprint {
    /// Hash of the source with every excluded range left out. Two sources
    /// that differ only inside excluded ranges have the same fingerprint.
    pub fingerprint: String,
    /// The class names whose `@Component` was read, in source order.
    pub components: Vec<String>,
    /// For each of `components`, the hash of what is left out of it.
    pub component_fingerprints: Vec<String>,
    /// The ranges left out of the fingerprint, in source order: the inside of
    /// each `template` / `styles` value, its quotes or brackets excluded.
    pub excluded: Vec<Span>,
}

/// Parse `source` and take its HMR fingerprint for the components named in
/// `class_names` (the ones the transform compiled).
///
/// A source with syntax errors excludes nothing (nor does one that nests
/// deeper than [`crate::parser::MAX_SOURCE_DEPTH`]): what the parser recovered
/// is not something to trust with an HMR decision, so any edit that leaves
/// it broken reloads the page.
pub fn component_hmr_fingerprint(
    allocator: &Allocator,
    path: &str,
    source: &str,
    class_names: &[&str],
) -> ComponentHmrFingerprint {
    if class_names.is_empty() || !source_fits(source) {
        return ComponentHmrFingerprint::default().hash(source);
    }
    let source_type = SourceType::from_path(path).unwrap_or_default();
    let parser_ret = Parser::new(allocator, source, source_type).parse();
    if !parser_ret.diagnostics.is_empty() {
        return ComponentHmrFingerprint::default().hash(source);
    }
    let consts = collect_string_consts(allocator, &parser_ret.program);
    let classes = crate::util::declared_classes(&parser_ret.program);
    hmr_fingerprint_of_classes(&classes, source, &consts, |name| class_names.contains(&name))
}

/// [`component_hmr_fingerprint`] of an already parsed program with these
/// [`declared_classes`](crate::util::declared_classes). `consts` must
/// be collected from the same program; `is_compiled` says which class names
/// to read.
pub(super) fn hmr_fingerprint_of_classes(
    declared_classes: &[crate::util::DeclaredClass<'_, '_>],
    source: &str,
    consts: &StringConsts<'_>,
    is_compiled: impl Fn(&str) -> bool,
) -> ComponentHmrFingerprint {
    let mut result = ComponentHmrFingerprint::default();
    // Every class the transform compiles, nested ones too. A name two classes
    // declare compiles without HMR, so neither is read, nor is a `namespace`
    // member.
    let ambiguous = super::transform::ambiguous_class_names(declared_classes);
    for declared in declared_classes {
        let class = declared.class;
        let Some(id) = &class.id else { continue };
        if declared.namespace.is_some()
            || ambiguous.contains(id.name.as_str())
            || !is_compiled(id.name.as_str())
        {
            continue;
        }
        if let Some(fingerprint) = read_component(class, source, consts, &mut result.excluded) {
            result.components.push(id.name.to_string());
            result.component_fingerprints.push(fingerprint);
        }
    }
    result.excluded.sort_unstable_by_key(|span| span.start);
    result.hash(source)
}

/// Push the inside of each literal `template` / `styles` value in `class`'s
/// `@Component({...})`, and return their hash. `None` when the class doesn't
/// have that decorator with an object literal argument.
fn read_component(
    class: &Class<'_>,
    source: &str,
    consts: &StringConsts<'_>,
    excluded: &mut Vec<Span>,
) -> Option<String> {
    let decorator = find_component_decorator(&class.decorators, consts)?;
    let config = crate::directive::class_decorator_config(decorator)?;
    let mut hash = Hash::default();
    for property in &config.properties {
        let ObjectPropertyKind::ObjectProperty(property) = property else { continue };
        // `get template() {}`, `styles() {}` and `{ styles }` name the field
        // but hold no literal; a computed key's name is not read.
        if property.shorthand || property.key.is_computed() {
            continue;
        }
        let name = match &property.key {
            PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
            PropertyKey::StaticStringLiteral(lit) | PropertyKey::StringLiteral(lit) => {
                lit.value.as_str()
            }
            _ => None,
        };
        // `template` is a string; `styles` is a string or an array of them.
        let literal = match (name, &property.value) {
            (
                Some("template" | "styles"),
                Expression::StringLiteral(_) | Expression::TemplateLiteral(_),
            )
            | (Some("styles"), Expression::ArrayExpression(_)) => property.value.span(),
            _ => continue,
        };
        // Keep the quotes or brackets: `styles: []` and `styles: ''` stay
        // apart, and the value's shape is part of the fingerprint.
        if literal.end > literal.start + 2 {
            excluded.push(Span::new(literal.start + 1, literal.end - 1));
        }
        hash.write(&source.as_bytes()[literal.start as usize..literal.end as usize]);
        hash.end();
    }
    Some(hash.finish())
}

impl ComponentHmrFingerprint {
    /// Hashes `source` without the excluded ranges, which are in order.
    fn hash(mut self, source: &str) -> Self {
        let bytes = source.as_bytes();
        let mut hash = Hash::default();
        let mut cursor = 0;
        for span in &self.excluded {
            // Of a component in a value of another one
            if (span.start as usize) < cursor {
                continue;
            }
            hash.write(&bytes[cursor..span.start as usize]);
            cursor = span.end as usize;
        }
        hash.write(&bytes[cursor..]);
        self.fingerprint = hash.finish();
        self
    }
}

/// Two independently seeded 64-bit SipHashes plus the length. Both
/// fingerprints of a comparison come from the same build, so the std
/// hasher's fixed keys are enough; it is not meant to resist an attacker.
struct Hash {
    first: DefaultHasher,
    second: DefaultHasher,
    length: usize,
}

impl Default for Hash {
    fn default() -> Self {
        let mut second = DefaultHasher::new();
        second.write_u64(0x9e37_79b9_7f4a_7c15);
        Self { first: DefaultHasher::new(), second, length: 0 }
    }
}

impl Hash {
    fn write(&mut self, bytes: &[u8]) {
        self.first.write(bytes);
        self.second.write(bytes);
        self.length += bytes.len();
    }

    /// Ends a part. The byte is in no UTF-8 text.
    fn end(&mut self) {
        self.write(&[0xff]);
    }

    fn finish(&self) -> String {
        format!("{:016x}{:016x}-{:x}", self.first.finish(), self.second.finish(), self.length)
    }
}
