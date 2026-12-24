//! A fingerprint of a component file that ignores the templates and styles of
//! its components, for the HMR versus full-reload decision.
//!
//! A build tool keeps the fingerprint of each component file it compiled.
//! When the file changes, it takes the fingerprint again: if the two are
//! equal, the edit stayed inside the [`HOT_FIELDS`] of its components, so an
//! HMR update is enough. Anything else (the class body, an import, another
//! decorator field) changes the fingerprint, and the page has to reload. The
//! fingerprint of each component, of what the first one leaves out of it, tells
//! which of them to update.
//!
//! It is the decision `collectHmrCandidates` of the Angular CLI makes: a field
//! may be added, removed or moved too, and what is between the fields of the
//! decorator doesn't count. A value may read other declarations than before
//! (`template: TPL` for `'<p/>'`). The page doesn't pass those to the update
//! function, but only the class metadata there names them. The differences:
//! - `styleUrls` is such a field here. The CLI has the misspelled `stylesUrl`.
//! - A decorator with a spread or a method, and one next to another decorator,
//!   is compared too. The CLI reloads for any change of those.
//!
//! The fingerprint covers the whole source text with those fields left out.
//! Only the components the compiler compiled are looked at (the caller names
//! them), and only through Angular's own `@Component`, found by its
//! `@angular/core` import like the transform finds it.

use std::hash::{DefaultHasher, Hasher};

use oxc_allocator::Allocator;
use oxc_ast::ast::{Class, ObjectPropertyKind, PropertyKey};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};

use super::decorator::find_component_decorator;
use crate::directive::{StringConsts, collect_string_consts};
use crate::parser::source_fits;

/// The fields of `@Component` that an HMR update brings.
const HOT_FIELDS: [&str; 5] = ["styleUrl", "styleUrls", "styles", "template", "templateUrl"];

/// The HMR fingerprint of a component file.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ComponentHmrFingerprint {
    /// Hash of the source without the templates and styles of `components`. Two
    /// sources that differ only in those have the same fingerprint.
    pub fingerprint: String,
    /// The class names whose `@Component` was read, in source order.
    pub components: Vec<String>,
    /// For each of `components`, the hash of its templates and styles, as
    /// written.
    pub component_fingerprints: Vec<String>,
    /// The values left out of the fingerprint, in source order.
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
        return Reader::default().finish(source);
    }
    let source_type = SourceType::from_path(path).unwrap_or_default();
    let parser_ret = Parser::new(allocator, source, source_type).parse();
    if !parser_ret.diagnostics.is_empty() {
        return Reader::default().finish(source);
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
    let mut reader = Reader::default();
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
        if let Some(fingerprint) = reader.read_component(class, source, consts) {
            reader.result.components.push(id.name.to_string());
            reader.result.component_fingerprints.push(fingerprint);
        }
    }
    reader.finish(source)
}

#[derive(Default)]
struct Reader {
    /// What the fingerprint of the file leaves out around the other fields of
    /// a decorator: the hot fields, and what separates fields.
    gaps: Vec<Span>,
    result: ComponentHmrFingerprint,
}

impl Reader {
    /// Leaves the hot fields of `class`'s `@Component({...})` out, and returns
    /// their hash. `None` when the class doesn't have that decorator with an
    /// object literal argument.
    fn read_component(
        &mut self,
        class: &Class<'_>,
        source: &str,
        consts: &StringConsts<'_>,
    ) -> Option<String> {
        let decorator = find_component_decorator(&class.decorators, consts)?;
        let config = crate::directive::class_decorator_config(decorator)?;
        let mut hot = Vec::new();
        let mut start = config.span.start + 1;
        for property in &config.properties {
            if let Some((name, value)) = hot_field(property) {
                hot.push((name, value));
            } else {
                let kept = property.span();
                self.gaps.push(Span::new(start, kept.start));
                start = kept.end;
            }
        }
        self.gaps.push(Span::new(start, config.span.end - 1));

        self.result.excluded.extend(hot.iter().map(|(_, value)| *value));
        hot.sort_by_key(|(name, _)| *name);
        let mut hash = Hash::default();
        for (name, value) in hot {
            hash.write(name.as_bytes());
            hash.end();
            hash.write(&source.as_bytes()[value.start as usize..value.end as usize]);
            hash.end();
        }
        Some(hash.finish())
    }

    /// Hashes `source` without the gaps.
    fn finish(mut self, source: &str) -> ComponentHmrFingerprint {
        self.gaps.sort_unstable_by_key(|gap| gap.start);
        self.result.excluded.sort_unstable_by_key(|span| span.start);
        let bytes = source.as_bytes();
        let mut hash = Hash::default();
        let mut cursor = 0;
        for gap in &self.gaps {
            // Of a component in a hot field of another one
            if (gap.start as usize) < cursor {
                continue;
            }
            hash.write(&bytes[cursor..gap.start as usize]);
            // What is on the two sides stays apart.
            hash.end();
            cursor = gap.end as usize;
        }
        hash.write(&bytes[cursor..]);
        self.result.fingerprint = hash.finish();
        self.result
    }
}

/// The name of a property that is one of the [`HOT_FIELDS`], and where its
/// value is. `get template() {}`, `styles() {}` and `{ styles }` name the field
/// but hold no value; a computed key's name is not read.
fn hot_field(property: &ObjectPropertyKind<'_>) -> Option<(&'static str, Span)> {
    let ObjectPropertyKind::ObjectProperty(property) = property else { return None };
    if property.shorthand {
        return None;
    }
    let name = match &property.key {
        PropertyKey::StaticIdentifier(id) => id.name.as_str(),
        PropertyKey::StaticStringLiteral(lit) => lit.value.as_str()?,
        _ => return None,
    };
    let name = HOT_FIELDS.into_iter().find(|field| *field == name)?;
    Some((name, property.value.span()))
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
