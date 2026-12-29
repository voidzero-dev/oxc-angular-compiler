//! A source file that code is written into, or whose text a check file gets a copy of.
//!
//! Stands for the parts of a `ts.SourceFile` that the import manager reads: the import declarations
//! and the names that the file already has (`identifiers`). It also knows what a copy may not have.
//! The file is only parsed if someone asks for these, which is never for a check file without a copied
//! source.

use std::cell::OnceCell;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    BindingIdentifier, ComputedMemberExpression, ExportAllDeclaration, ExportFromDeclaration,
    Expression, IdentifierName, IdentifierReference, ImportDeclaration as ImportDeclarationNode,
    ImportDeclarationSpecifier, ImportOrExportKind, LabelIdentifier, PropertyKey, Statement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};
use oxc_str::JSStr;
use rustc_hash::FxHashSet;

/// A source file. It can be in an arena.
pub struct SourceFile<'t> {
    /// The path, which says how the text is parsed.
    path: &'t str,
    /// The text.
    text: &'t str,
    allocator: &'t Allocator,
    parsed: OnceCell<Parsed<'t>>,
}

struct Parsed<'t> {
    imports: &'t [ImportDeclaration<'t>],
    /// Sorted.
    identifiers: &'t [&'t str],
    /// See [`SourceFile::declarations_for_others`].
    declarations_for_others: &'t [Span],
}

/// An import declaration that a name can be added to or taken from: it binds names, and not only
/// types.
#[derive(Clone, Copy, Debug)]
pub struct ImportDeclaration<'t> {
    /// The specifier.
    pub module: &'t str,
    /// `importClause.namedBindings`.
    pub bindings: NamedBindings<'t>,
}

/// What an import declaration binds, but for a default import.
#[derive(Clone, Copy, Debug)]
pub enum NamedBindings<'t> {
    /// `* as name`
    Namespace(&'t str),
    /// `{ name, name as alias }`
    Named {
        /// The bytes from the opening to the closing brace.
        span: Span,
        /// The names.
        elements: &'t [ImportSpecifier<'t>],
    },
}

/// `ts.ImportSpecifier`.
#[derive(Clone, Copy, Debug)]
pub struct ImportSpecifier<'t> {
    /// Whether it is a `type`.
    pub is_type_only: bool,
    /// The name of the export, if the file has another one for it.
    pub property_name: Option<&'t str>,
    /// The name in the file.
    pub name: &'t str,
}

/// Whether the comments before the first token turn the checks of TypeScript off (`@ts-nocheck`).
/// The last one with `@ts-check` or `@ts-nocheck` counts (`processCommentPragmas`).
pub fn has_no_check(text: &str) -> bool {
    let mut rest = text;
    if rest.starts_with("#!") {
        rest = rest.find(['\n', '\r']).map_or("", |end| &rest[end..]);
    }
    let mut result = false;
    loop {
        rest = rest.trim_start_matches(|it: char| it.is_whitespace() || it == '\u{feff}');
        if let Some(comment) = rest.strip_prefix("/*") {
            let Some(end) = comment.find("*/") else { return result };
            rest = &comment[end + 2..];
        } else if let Some(comment) = rest.strip_prefix("//") {
            let end = comment.find(['\n', '\r', '\u{2028}', '\u{2029}']).unwrap_or(comment.len());
            let (line, after) = comment.split_at(end);
            rest = after;
            let line = line.strip_prefix('/').unwrap_or(line).trim_start();
            let name = line.split(|it: char| it.is_whitespace() || it == ':').next();
            match name {
                Some(name) if name.eq_ignore_ascii_case("@ts-nocheck") => result = true,
                Some(name) if name.eq_ignore_ascii_case("@ts-check") => result = false,
                _ => {}
            }
        } else {
            return result;
        }
    }
}

impl<'t> SourceFile<'t> {
    /// A file with its text. What is parsed goes into `allocator`.
    pub fn new(path: &'t str, text: &'t str, allocator: &'t Allocator) -> Self {
        Self { path, text, allocator, parsed: OnceCell::new() }
    }

    /// The text.
    pub fn text(&self) -> &'t str {
        self.text
    }

    /// The byte of an offset in UTF-16 units, or the end of the text.
    pub fn byte(&self, units: u32) -> usize {
        let units = units as usize;
        if self.text.is_ascii() {
            return units.min(self.text.len());
        }
        let mut offset = 0;
        for (byte, c) in self.text.char_indices() {
            if offset >= units {
                return byte;
            }
            offset += c.len_utf16();
        }
        self.text.len()
    }

    /// The import declarations at the top level that bind a namespace or names.
    pub fn imports(&self) -> &[ImportDeclaration<'t>] {
        self.parsed().imports
    }

    /// The bytes of the declarations at the top level that are for the whole program or for another
    /// module: `declare global { … }` and `declare module './other' { … }`. A second one like it would
    /// declare the same things again, and the file itself sees those of the first one.
    pub fn declarations_for_others(&self) -> &[Span] {
        self.parsed().declarations_for_others
    }

    /// Whether the file has an identifier with this name (`sourceFile.identifiers`). A name in a
    /// JSDoc comment is also one for TypeScript; here it is not.
    pub fn has_identifier(&self, name: &str) -> bool {
        // Most new names are nowhere in the file.
        self.text.contains(name) && self.parsed().identifiers.binary_search(&name).is_ok()
    }

    fn parsed(&self) -> &Parsed<'t> {
        self.parsed.get_or_init(|| {
            let source_type = SourceType::from_path(self.path).unwrap_or_else(|_| SourceType::ts());
            let parser = Parser::new(self.allocator, self.text, source_type);
            let program = &*self.allocator.alloc(parser.parse().program);
            let mut identifiers = Identifiers::default();
            identifiers.visit_program(program);
            let imports = program.body.iter().filter_map(|statement| match statement {
                Statement::ImportDeclaration(node) => {
                    import_declaration(node, self.text, self.allocator)
                }
                _ => None,
            });
            let imports = self.allocator.alloc_slice_copy(&imports.collect::<Vec<_>>());
            let for_others = program.body.iter().filter_map(|statement| match statement {
                Statement::TSGlobalDeclaration(node) => Some(node.span),
                Statement::TSExternalModuleDeclaration(node) => Some(node.span),
                _ => None,
            });
            let for_others = self.allocator.alloc_slice_copy(&for_others.collect::<Vec<_>>());
            let mut names: Vec<_> = identifiers.names.into_iter().collect();
            names.sort_unstable();
            Parsed {
                imports,
                identifiers: self.allocator.alloc_slice_copy(&names),
                declarations_for_others: for_others,
            }
        })
    }
}

fn import_declaration<'t>(
    node: &ImportDeclarationNode<'t>,
    text: &str,
    allocator: &'t Allocator,
) -> Option<ImportDeclaration<'t>> {
    // Side-effect imports are ignored, or type-only imports.
    if node.import_kind == ImportOrExportKind::Type {
        return None;
    }
    let module = node.source.value.as_str()?;
    let mut elements = Vec::new();
    for specifier in node.specifiers.as_ref()? {
        match specifier {
            ImportDeclarationSpecifier::ImportNamespaceSpecifier(namespace) => {
                let bindings = NamedBindings::Namespace(namespace.local.name.as_str());
                return Some(ImportDeclaration { module, bindings });
            }
            ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {}
            ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                let has_alias = specifier.imported.span() != specifier.local.span;
                elements.push(ImportSpecifier {
                    is_type_only: specifier.import_kind == ImportOrExportKind::Type,
                    property_name: has_alias.then(|| specifier.imported.name().as_str()),
                    name: specifier.local.name.as_str(),
                });
            }
        }
    }
    let span = braces(text, Span::new(node.span.start, node.source.span.start))?;
    let bindings = NamedBindings::Named { span, elements: allocator.alloc_slice_copy(&elements) };
    Some(ImportDeclaration { module, bindings })
}

/// The bytes from the first opening to the last closing brace of an import declaration, which the
/// syntax tree does not have. `None` without them: there is only a default import.
fn braces(text: &str, within: Span) -> Option<Span> {
    let (mut at, end) = (within.start as usize, within.end as usize);
    let (mut start, mut last) = (None, None);
    while at < end {
        let rest = &text[at..end];
        let skipped = match rest.as_bytes()[0] {
            b'/' if rest.starts_with("//") => rest.find(['\n', '\r'])?,
            b'/' if rest.starts_with("/*") => rest.find("*/")? + 2,
            // The name of an export can be a string.
            quote @ (b'"' | b'\'') => rest[1..].find(char::from(quote))? + 2,
            b'{' => {
                start = start.or(Some(at));
                1
            }
            b'}' => {
                last = Some(at + 1);
                1
            }
            _ => rest.chars().next().map_or(1, char::len_utf8),
        };
        at += skipped;
    }
    let position = |at: usize| u32::try_from(at).ok();
    Some(Span::new(position(start?)?, position(last?)?))
}

/// Collects what TypeScript's parser interns as an identifier.
#[derive(Default)]
struct Identifiers<'t> {
    names: FxHashSet<&'t str>,
}

impl<'t> Identifiers<'t> {
    fn add_literal(&mut self, expression: &Expression<'t>) {
        match expression {
            Expression::StringLiteral(literal) => {
                self.names.extend(literal.value.as_str());
            }
            Expression::NumericLiteral(literal) => {
                self.names.extend(literal.raw.map(|raw| raw.as_str()));
            }
            Expression::TemplateLiteral(literal) => {
                self.names.extend(literal.single_quasi().and_then(JSStr::as_str));
            }
            _ => {}
        }
    }
}

impl<'t> Visit<'t> for Identifiers<'t> {
    fn visit_identifier_name(&mut self, it: &IdentifierName<'t>) {
        self.names.insert(it.name.as_str());
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'t>) {
        self.names.insert(it.name.as_str());
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'t>) {
        self.names.insert(it.name.as_str());
    }

    fn visit_label_identifier(&mut self, it: &LabelIdentifier<'t>) {
        self.names.insert(it.name.as_str());
    }

    fn visit_property_key(&mut self, it: &PropertyKey<'t>) {
        if let Some(expression) = it.as_expression() {
            self.add_literal(expression);
        }
        walk::walk_property_key(self, it);
    }

    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'t>) {
        self.add_literal(&it.expression);
        walk::walk_computed_member_expression(self, it);
    }

    fn visit_import_declaration(&mut self, it: &ImportDeclarationNode<'t>) {
        self.names.extend(it.source.value.as_str());
        walk::walk_import_declaration(self, it);
    }

    fn visit_export_from_declaration(&mut self, it: &ExportFromDeclaration<'t>) {
        self.names.extend(it.source.value.as_str());
        walk::walk_export_from_declaration(self, it);
    }

    fn visit_export_all_declaration(&mut self, it: &ExportAllDeclaration<'t>) {
        self.names.extend(it.source.value.as_str());
        walk::walk_export_all_declaration(self, it);
    }
}

#[cfg(test)]
mod tests {
    use super::has_no_check;

    #[test]
    fn finds_the_comment_that_turns_the_checks_off() {
        for text in [
            "// @ts-nocheck\nlet a;",
            "\u{feff}\n/* license */ //@ts-nocheck why\r\nlet a;",
            "#!/usr/bin/env node\n/// @TS-nocheck: why",
            "// @ts-check\n// @ts-nocheck\n",
        ] {
            assert!(has_no_check(text), "{text}");
        }
        for text in [
            "",
            "let a; // @ts-nocheck",
            ";// @ts-nocheck",
            "/* @ts-nocheck */ let a;",
            "// no @ts-nocheck",
            "// @ts-nochecks",
            "// @ts-nocheck\n// @ts-check\n",
            "/* // @ts-nocheck",
        ] {
            assert!(!has_no_check(text), "{text}");
        }
    }
}
