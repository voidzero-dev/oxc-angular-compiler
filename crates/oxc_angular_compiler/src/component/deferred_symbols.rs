//! ngtsc's `DeferredSymbolTracker`, for what `@Component.deferredImports` names: whether `@defer`
//! can load the module of an import declaration, or other code of the file needs its names too.
//!
//! ngtsc drops each use of an import that a component only defers. Every component marks the names
//! in its `deferredImports` before any is resolved, and those in its `imports` that only its
//! `@defer` blocks need when its turn comes. A declaration can go once no use of its names is left.

use std::cell::OnceCell;

use oxc_ast::ast::{
    ArrayExpression, Class, ExportSpecifier, Expression, IdentifierReference, ImportDeclaration,
    ImportDeclarationSpecifier, ObjectExpression, ObjectProperty, ObjectPropertyKind, Program,
    PropertyKey, Statement, TSClassImplements, TSExternalModuleDeclaration,
    TSImportEqualsDeclaration, TSInterfaceDeclaration, TSType,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{Scoping, SymbolFlags, SymbolId};
use oxc_span::{GetSpan, Span};

#[cfg(feature = "cross_file_elision")]
use super::class_errors::is_standalone_component;
use super::class_errors::{ConstsOf, LocalKind, local_kind};
use super::metadata::AngularVersion;
use crate::directive::{
    StringConsts, class_decorator_config, config_property, find_angular_class_decorator,
    try_unwrap_forward_ref,
};

/// The message of NG8014 for a [`KeptImport`].
pub const KEPT_DEFERRED_IMPORT: &str = "This import contains symbols that are used both inside and outside of the \
     `@Component.deferredImports` fields in the file. This renders all these defer imports useless \
     as this import remains and its module is eagerly loaded. To fix this, make sure that all \
     symbols from the import are *only* used within `@Component.deferredImports` arrays and there \
     are no other references to those symbols present in this file.";

/// What other files say of the names of a file, which decides whether some of its code uses an
/// import.
pub(super) trait OtherNames {
    /// Whether `name`, an import, is a namespace or has one.
    fn is_namespace(&self, name: &str) -> bool;

    /// Whether the code in the file's `declare module` for `module` finds an export of that by
    /// `name`, before an import of the file: a value, or for `for_namespace` a namespace.
    fn is_exported(&self, module: &str, name: &str, for_namespace: bool) -> bool;
}

/// A file with components that have `deferredImports`.
#[derive(Clone, Copy)]
pub(super) struct DeferredSymbols<'s, 'o, 'a> {
    pub program: &'a Program<'a>,
    pub scoping: &'s Scoping,
    pub consts_of: ConstsOf<'s, 'a>,
    pub version: Option<AngularVersion>,
    pub implicit_standalone: bool,
    pub others: &'o dyn OtherNames,
}

/// An import declaration with a name in `deferredImports` that has uses which no `deferredImports`
/// marks (`getNonRemovableDeferredImports`).
pub(super) struct KeptImport<'a> {
    pub span: Span,
    /// The names with such uses, and how many. `None` if marks do not help: ngtsc keeps a
    /// declaration with a name that the file does not use at all.
    pub uses: Option<Vec<UsedName<'a>>>,
}

/// A name of a [`KeptImport`] with uses that nothing marks.
#[derive(Clone, Copy)]
pub(super) struct UsedName<'a> {
    pub name: &'a str,
    #[cfg(feature = "cross_file_elision")]
    pub symbol: SymbolId,
    pub count: usize,
}

impl<'a> DeferredSymbols<'_, '_, 'a> {
    /// The declarations that import what the `deferredImports` of the component `class` name, once
    /// for each name, and that have to stay unless the `imports` of components mark the rest.
    ///
    /// `marked` keeps what the `deferredImports` of all components of the file name. The `classes`
    /// of the file are only asked for that.
    pub fn kept_imports(
        &self,
        class: &'a Class<'a>,
        classes: impl IntoIterator<Item = &'a Class<'a>>,
        marked: &OnceCell<Vec<SymbolId>>,
    ) -> Vec<KeptImport<'a>> {
        let names = self.deferred_names(class);
        if names.is_empty() {
            return Vec::new();
        }
        let marked = marked.get_or_init(|| {
            let names = classes.into_iter().flat_map(|class| self.deferred_names(class));
            names.filter_map(|name| self.symbol_of(name)).collect()
        });
        // What is known of the declarations, by where they are.
        let mut known: Vec<(Span, Option<Vec<UsedName<'a>>>)> = Vec::new();
        let mut kept = Vec::new();
        for name in names {
            let Some(import) = self.symbol_of(name).and_then(|symbol| self.import_of(symbol))
            else {
                continue;
            };
            let at = known.iter().position(|(span, _)| *span == import.span);
            let at = at.unwrap_or_else(|| {
                known.push((import.span, self.unmarked_uses(import, marked)));
                known.len() - 1
            });
            let uses = &known[at].1;
            if uses.as_ref().is_none_or(|uses| !uses.is_empty()) {
                kept.push(KeptImport { span: import.span, uses: uses.clone() });
            }
        }
        kept
    }

    /// The identifiers that the `imports` of the component `class` have for `symbol`, which it
    /// marks if only its `@defer` blocks need the class.
    #[cfg(feature = "cross_file_elision")]
    pub fn entries_of(
        &self,
        class: &'a Class<'a>,
        symbol: SymbolId,
    ) -> Vec<&'a IdentifierReference<'a>> {
        let mut names = Vec::new();
        if let Some((config, consts)) = self.component(class)
            && let Some(Expression::ArrayExpression(imports)) = config_property(config, "imports")
            && is_standalone_component(class, consts, self.implicit_standalone)
        {
            names.extend(identifiers(imports, consts));
            names.retain(|name| self.symbol_of(name) == Some(symbol));
        }
        names
    }

    fn component(
        &self,
        class: &'a Class<'a>,
    ) -> Option<(&'a ObjectExpression<'a>, &StringConsts<'a>)> {
        let consts = (self.consts_of)(class);
        let decorator = find_angular_class_decorator(&class.decorators, "Component", consts)?;
        Some((class_decorator_config(decorator)?, consts))
    }

    /// The identifiers that the `deferredImports` of a component mark
    /// (`collectExplicitlyDeferredSymbols`): `A` or `forwardRef(() => A)` in an array literal, of
    /// a `@defer` block from v22.2.
    fn deferred_names(&self, class: &'a Class<'a>) -> Vec<&'a IdentifierReference<'a>> {
        let mut found = Vec::new();
        let Some((config, consts)) = self.component(class) else { return found };
        let version = self.version;
        match config_property(config, "deferredImports") {
            Some(Expression::ArrayExpression(list))
                if version.is_some_and(|v| !v.requires_named_deferred_imports()) =>
            {
                found.extend(identifiers(list, consts));
            }
            Some(Expression::ObjectExpression(blocks))
                if version.is_none_or(|v| v.supports_named_deferred_imports()) =>
            {
                for property in &blocks.properties {
                    if let ObjectPropertyKind::ObjectProperty(property) = property
                        && matches!(
                            property.key,
                            PropertyKey::StaticIdentifier(_) | PropertyKey::StaticStringLiteral(_)
                        )
                        && let Expression::ArrayExpression(list) = &property.value
                    {
                        found.extend(identifiers(list, consts));
                    }
                }
            }
            _ => {}
        }
        // Those of a component of which it isn't known whether it is standalone count too: ngtsc may
        // have no error.
        if !found.is_empty()
            && !matches!(
                local_kind(class, consts, self.implicit_standalone),
                Some(LocalKind::Declarable { standalone: Some(true) | None, .. })
            )
        {
            found.clear();
        }
        found
    }

    fn symbol_of(&self, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        self.scoping.get_reference(id.reference_id.get()?).symbol_id()
    }

    /// The declaration that imports `symbol`.
    fn import_of(&self, symbol: SymbolId) -> Option<&'a ImportDeclaration<'a>> {
        self.program.body.iter().find_map(|statement| {
            let Statement::ImportDeclaration(import) = statement else { return None };
            let mut specifiers = import.specifiers.iter().flatten();
            specifiers.any(|it| it.local().symbol_id() == symbol).then_some(&**import)
        })
    }

    /// The uses of the names of `import` that `marked` has not (`canDefer`). `None` if one of the
    /// names has no use at all.
    fn unmarked_uses(
        &self,
        import: &'a ImportDeclaration<'a>,
        marked: &[SymbolId],
    ) -> Option<Vec<UsedName<'a>>> {
        let counts_extends = self.version.is_none_or(|v| v.tracks_extends_of_deferred_imports());
        let specifiers = || import.specifiers.iter().flatten();
        // `extractImportedSymbols` reads the named bindings, and the default one only without those.
        let is_named = |specifier: &ImportDeclarationSpecifier<'_>| {
            !matches!(specifier, ImportDeclarationSpecifier::ImportDefaultSpecifier(_))
        };
        let has_named = specifiers().any(is_named);
        let mut unmarked = Vec::new();
        for specifier in specifiers() {
            let is_type = import.import_kind.is_type()
                || matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(specifier)
                    if specifier.import_kind.is_type());
            if is_type || has_named && !is_named(specifier) {
                continue;
            }
            let local = specifier.local();
            let symbol = local.symbol_id();
            // Another declaration of the name hides which uses are the import's.
            if (self.scoping.symbol_flags(symbol) - SymbolFlags::Import).is_value() {
                continue;
            }
            let mut uses = ImportUses {
                scoping: self.scoping,
                symbol,
                others: self.others,
                name: local.name.as_str(),
                augmented: None,
                is_qualifier: false,
                counts_extends,
                count: 0,
            };
            uses.visit_program(self.program);
            if uses.count == 0 {
                return None;
            }
            let count =
                uses.count.saturating_sub(marked.iter().filter(|it| **it == symbol).count());
            if count > 0 {
                unmarked.push(UsedName {
                    name: local.name.as_str(),
                    #[cfg(feature = "cross_file_elision")]
                    symbol,
                    count,
                });
            }
        }
        Some(unmarked)
    }
}

/// The classes that a list names, `A` or `forwardRef(() => A)`.
fn identifiers<'a>(
    list: &'a ArrayExpression<'a>,
    consts: &StringConsts<'a>,
) -> impl Iterator<Item = &'a IdentifierReference<'a>> {
    let entries = list.elements.iter().filter_map(|entry| entry.as_expression());
    entries.filter_map(move |entry| {
        match try_unwrap_forward_ref(entry, Some(consts)).unwrap_or(entry) {
            Expression::Identifier(name) => Some(&**name),
            _ => None,
        }
    })
}

/// How often the file uses an import, like ngtsc's `lookupIdentifiersInSourceFile`: not in a type,
/// nor in the shorthands `{A}` and `export {A}`, whose symbol TypeScript takes to be the property
/// or the export.
struct ImportUses<'s, 'a> {
    scoping: &'s Scoping,
    symbol: SymbolId,
    others: &'s dyn OtherNames,
    name: &'a str,
    /// The specifier of the `declare module` around the code.
    augmented: Option<&'a str>,
    /// Whether the code is the `A.b` of `import B = A.b`, where TypeScript looks for a namespace.
    is_qualifier: bool,
    /// Whether `extends A` counts (since 22.1.2).
    counts_extends: bool,
    count: usize,
}

impl<'a> Visit<'a> for ImportUses<'_, 'a> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        let symbol = id
            .reference_id
            .get()
            .and_then(|reference| self.scoping.get_reference(reference).symbol_id());
        if symbol != Some(self.symbol) {
            return;
        }
        let is_other = self.is_qualifier && !self.others.is_namespace(self.name)
            || self.augmented.is_some_and(|module| {
                self.others.is_exported(module, self.name, self.is_qualifier)
            });
        self.count += usize::from(!is_other);
    }

    fn visit_object_property(&mut self, property: &ObjectProperty<'a>) {
        if !property.shorthand {
            walk::walk_object_property(self, property);
        }
    }

    fn visit_export_specifier(&mut self, specifier: &ExportSpecifier<'a>) {
        if specifier.local.span() != specifier.exported.span() {
            walk::walk_export_specifier(self, specifier);
        }
    }

    fn visit_class(&mut self, class: &Class<'a>) {
        if self.counts_extends {
            walk::walk_class(self, class);
            return;
        }
        for decorator in &class.decorators {
            self.visit_decorator(decorator);
        }
        self.visit_class_body(&class.body);
    }

    fn visit_ts_type(&mut self, _: &TSType<'a>) {}

    fn visit_ts_class_implements(&mut self, _: &TSClassImplements<'a>) {}

    /// The names of its members are no types, but what it extends is one.
    fn visit_ts_interface_declaration(&mut self, interface: &TSInterfaceDeclaration<'a>) {
        self.visit_ts_interface_body(&interface.body);
    }

    fn visit_ts_external_module_declaration(&mut self, module: &TSExternalModuleDeclaration<'a>) {
        self.augmented = module.id.value.as_str();
        walk::walk_ts_external_module_declaration(self, module);
        self.augmented = None;
    }

    fn visit_ts_import_equals_declaration(&mut self, import: &TSImportEqualsDeclaration<'a>) {
        self.is_qualifier = true;
        walk::walk_ts_import_equals_declaration(self, import);
        self.is_qualifier = false;
    }
}
