//! Ported from `@angular/compiler-cli`, `src/ngtsc/translator/src/import_manager/**`.
//!
//! Only with the configuration of the type checker: a new import is one of a namespace
//! (`forceGenerateNamespacesForNewImports`), in single quotes, and the imports that the file has
//! already are used where possible. Nothing asks for an import without a symbol, removes one or
//! renames one here.

use std::fmt::Write;

use oxc_allocator::Allocator;
use oxc_span::Span;
use rustc_hash::{FxHashMap, FxHashSet};

use super::source_file::{ImportDeclaration, ImportSpecifier, NamedBindings, SourceFile};

/// How a file refers to a symbol that it imports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportReference<'t> {
    /// By a name of its own.
    Identifier(&'t str),
    /// As a member of a namespace: `i1.Name`.
    Member(&'t str, &'t str),
}

impl ImportReference<'_> {
    /// Appends the reference to `out`. It is the same as a value and as a type.
    pub fn push_to(self, out: &mut String) {
        if let Self::Member(namespace, _) = self {
            out.push_str(namespace);
            out.push('.');
        }
        let (Self::Identifier(name) | Self::Member(_, name)) = self;
        out.push_str(name);
    }
}

/// Import manager that can be used to conveniently and efficiently generate imports. It
/// efficiently re-uses existing source file imports, or previous generated imports.
///
/// One is for one file. A check file starts empty and can get the text of its source later; both
/// are the same file for the manager.
pub struct ImportManager<'t> {
    allocator: &'t Allocator,
    /// The new imports: the specifier and the name of the namespace. Upstream also has them by the
    /// file, but one manager only gets requests for one.
    new_imports: Vec<(&'t str, &'t str)>,
    /// Keeps track of the `nextUniqueIndex` of the namespace imports: `i0`.
    next_unique_index: u32,
    /// Previously generated imports, by the module and the symbol (`directReuseCache`).
    direct_reuse_cache: FxHashMap<(&'t str, &'t str), ImportReference<'t>>,
    /// Previously generated namespaces, by the module (`namespaceImportReuseCache`).
    namespace_import_reuse_cache: FxHashMap<&'t str, &'t str>,
    /// The import declarations of the source that get more names, as their place in
    /// [`SourceFile::imports`].
    updated_imports: Vec<(usize, Vec<ImportSpecifier<'t>>)>,
    /// The names that were given to imports (`createGenerateUniqueIdentifierHelper`).
    generated_identifiers: FxHashSet<&'t str>,
}

/// What has to change in the file ([`ImportManager::finalize`]).
#[derive(Debug, Default)]
pub struct ImportChanges {
    /// The new import declarations, without a semicolon.
    pub new_imports: Vec<String>,
    /// The bytes of named bindings in the source, and the text that replaces them.
    pub updated_imports: Vec<(Span, String)>,
}

impl<'t> ImportManager<'t> {
    /// A manager for one file.
    pub fn new(allocator: &'t Allocator) -> Self {
        Self {
            allocator,
            new_imports: Vec::new(),
            next_unique_index: 0,
            direct_reuse_cache: FxHashMap::default(),
            namespace_import_reuse_cache: FxHashMap::default(),
            updated_imports: Vec::new(),
            generated_identifiers: FxHashSet::default(),
        }
    }

    /// Imports a symbol into a file, which is empty without a `source_file`.
    pub fn add_import<'n>(
        &mut self,
        source_file: Option<&SourceFile<'t>>,
        module: &'n str,
        name: &'n str,
    ) -> ImportReference<'n>
    where
        't: 'n,
    {
        // Attempt to re-use previous identical import requests.
        if let Some(&known) = self.direct_reuse_cache.get(&(module, name)) {
            return known;
        }
        if let Some(namespace) = self.namespace_import_reuse_cache.get(module) {
            return ImportReference::Member(namespace, name);
        }
        // Generate a new one, and cache it.
        let [module, name] = [module, name].map(|text| self.allocator.alloc_str(text));
        let reference = self.generate_new_import(source_file, module, name);
        self.direct_reuse_cache.insert((module, name), reference);
        reference
    }

    fn generate_new_import(
        &mut self,
        source_file: Option<&SourceFile<'t>>,
        module: &'t str,
        name: &'t str,
    ) -> ImportReference<'t> {
        // If desired, attempt to re-use original source file imports as a base, or as much as
        // possible. This may involve updates to existing import named bindings.
        if let Some(source_file) = source_file
            && let Some(reference) =
                self.attempt_to_reuse_existing_source_file_imports(source_file, module, name)
        {
            return reference;
        }
        // A new import needs to be generated. No candidate existing import was found.
        let namespace = self.allocator.alloc_str(&format!("i{}", self.next_unique_index));
        self.next_unique_index += 1;
        let namespace =
            self.generate_unique_identifier(source_file, namespace).unwrap_or(namespace);
        self.new_imports.push((module, namespace));
        // Capture the generated namespace import alone, to allow re-use.
        self.namespace_import_reuse_cache.insert(module, namespace);
        ImportReference::Member(namespace, name)
    }

    fn attempt_to_reuse_existing_source_file_imports(
        &mut self,
        source_file: &SourceFile<'t>,
        module: &'t str,
        name: &'t str,
    ) -> Option<ImportReference<'t>> {
        // Walk through all source-file top-level statements and search for import declarations
        // that already match the specified "moduleName" and can be updated to import the
        // given symbol. If no matching import can be found, the last import in the source-file
        // will be used as starting point for a new import that will be generated.
        let mut candidate_import_to_be_updated = None;
        for (place, import) in source_file.imports().iter().enumerate().rev() {
            if import.module != module {
                continue;
            }
            match &import.bindings {
                // A namespace import can be reused.
                NamedBindings::Namespace(namespace) => {
                    return Some(ImportReference::Member(namespace, name));
                }
                // Named imports can be re-used if a specific symbol is requested.
                NamedBindings::Named { elements, .. } => {
                    let existing_element = elements.iter().find(|element| {
                        !element.is_type_only
                            && element.property_name.unwrap_or(element.name) == name
                    });
                    if let Some(element) = existing_element {
                        return Some(ImportReference::Identifier(element.name));
                    }
                    // In case the symbol could not be found in an existing import, we
                    // keep track of the import declaration as it can be updated to include
                    // the specified symbol name without having to create a new import.
                    candidate_import_to_be_updated = Some(place);
                }
            }
        }

        // We have a candidate import. Update it to import what we need.
        let candidate = candidate_import_to_be_updated?;
        let file_unique_alias = self.generate_unique_identifier(Some(source_file), name);
        let specifier = ImportSpecifier {
            is_type_only: false,
            property_name: file_unique_alias.is_some().then_some(name),
            name: file_unique_alias.unwrap_or(name),
        };
        match self.updated_imports.iter_mut().find(|(place, _)| *place == candidate) {
            Some((_, specifiers)) => specifiers.push(specifier),
            None => self.updated_imports.push((candidate, vec![specifier])),
        }
        Some(ImportReference::Identifier(specifier.name))
    }

    /// Finds a name that the file does not have yet, starting with `symbol_name`. `None` if that is
    /// one.
    fn generate_unique_identifier(
        &mut self,
        source_file: Option<&SourceFile<'t>>,
        symbol_name: &'t str,
    ) -> Option<&'t str> {
        let is_unique_identifier = |generated: &FxHashSet<&'t str>, name: &str| {
            !source_file.is_some_and(|file| file.has_identifier(name)) && !generated.contains(name)
        };
        if is_unique_identifier(&self.generated_identifiers, symbol_name) {
            self.generated_identifiers.insert(symbol_name);
            return None;
        }
        let mut name = format!("{symbol_name}_1");
        let mut counter = 1;
        while !is_unique_identifier(&self.generated_identifiers, &name) {
            counter += 1;
            name.truncate(symbol_name.len());
            write!(name, "_{counter}").expect("a string can always be written to");
        }
        let name = self.allocator.alloc_str(&name);
        self.generated_identifiers.insert(name);
        Some(name)
    }

    /// Finalizes the import manager by computing all necessary import changes, printed.
    pub fn finalize(&self, source_file: Option<&SourceFile<'t>>) -> ImportChanges {
        let imports = source_file.map_or(&[][..], SourceFile::imports);
        // Collect original source file imports that need to be updated.
        let updated_imports = self.updated_imports.iter().filter_map(|(place, expressions)| {
            match imports.get(*place)? {
                ImportDeclaration { bindings: NamedBindings::Named { span, elements }, .. } => {
                    Some((*span, print_named_imports(elements.iter().chain(expressions))))
                }
                _ => None,
            }
        });
        // Collect all new imports to be added.
        let new_imports = self.new_imports.iter().map(|(module, namespace)| {
            let mut text = format!("import * as {namespace} from ");
            push_module_specifier(&mut text, module);
            text
        });
        ImportChanges {
            new_imports: new_imports.collect(),
            updated_imports: updated_imports.collect(),
        }
    }
}

/// Prints `ts.NamedImports` on one line, as TypeScript does. It would also keep the comments between
/// the names of the source, which are lost here.
fn print_named_imports<'s, 't: 's>(
    specifiers: impl Iterator<Item = &'s ImportSpecifier<'t>>,
) -> String {
    let mut text = String::from("{");
    let mut separator = " ";
    for &ImportSpecifier { is_type_only, property_name, name } in specifiers {
        text.push_str(separator);
        separator = ", ";
        if is_type_only {
            text.push_str("type ");
        }
        if let Some(property_name) = property_name {
            text.push_str(property_name);
            text.push_str(" as ");
        }
        text.push_str(name);
    }
    text.push_str(" }");
    text
}

/// Appends a string literal in single quotes as TypeScript prints one that is not from a file.
fn push_module_specifier(out: &mut String, module: &str) {
    out.push('\'');
    for c in module.chars() {
        match c {
            '\\' | '\'' => {
                out.push('\\');
                out.push(c);
            }
            ' '..='~' => out.push(c),
            '\t' => out.push_str("\\t"),
            '\u{b}' => out.push_str("\\v"),
            '\u{c}' => out.push_str("\\f"),
            '\u{8}' => out.push_str("\\b"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            _ => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    write!(out, "\\u{unit:04X}").expect("a string can always be written to");
                }
            }
        }
    }
    out.push('\'');
}
