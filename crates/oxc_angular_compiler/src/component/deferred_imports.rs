//! ngtsc's errors about the classes `@Component.deferredImports` loads lazily:
//!
//! - NG8014 for an import declaration that stays because the file also uses its
//!   names elsewhere (`DeferredSymbolTracker.getNonRemovableDeferredImports`),
//!   or for a class that `imports` brings in too (`validateNoImportOverlap`).
//! - NG8013 and NG8012 for a component or directive, or a pipe, that the
//!   template uses outside of a `@defer` block, or, from v22.2, in a block that
//!   doesn't list it. ngtsc finds these when it writes the type-check block
//!   (`typecheck/ops/scope.ts` and `expression.ts`), once the component has no
//!   other error.
//!
//! ```text
//!  resolve     import can't be removed ──▶ NG8014 only, the component stops
//!     │
//!     ├─ imports ∩ deferredImports ──────▶ NG8014
//!     ├─ class that can't be deferred ───▶ NG2022, NG2011
//!     ▼
//!  type check  match the template ───────▶ NG8013, NG8012
//! ```
//!
//! What a class of another file is comes from the cross-file analysis. Without
//! it, or when a class can't be read, no error depends on that class.

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Class, Expression, IdentifierReference, ImportDeclaration, ImportDeclarationSpecifier,
    ObjectExpression, ObjectPropertyKind, Program, PropertyKey, Statement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_diagnostics::OxcDiagnostic;
use oxc_semantic::{Scoping, SymbolId};
use oxc_span::{GetSpan, Span};
use oxc_str::Ident;

use super::class_errors::{ConstsOf, LocalKind, NamedImports, local_kind};
#[cfg(feature = "cross_file_elision")]
use super::cross_file_elision::{CrossFileAnalyzer, ImportedClass, ImportedKind};
use super::decorator::deferred_key;
use super::defer_resolver::{
    Candidate, CandidateUse, ClassUse, element_selector, order_candidates, template_selector,
    visit_pipes,
};
use super::metadata::AngularVersion;
#[cfg(feature = "cross_file_elision")]
use super::metadata::DirectiveSelector;
use crate::ast::expression::AngularExpression;
use crate::ast::r3::{
    R3BoundAttribute, R3BoundEvent, R3BoundText, R3BoundaryBlock, R3BoundaryErrorBlock,
    R3Component, R3DeferredBlock, R3Element, R3ForLoopBlock, R3Icu, R3IcuPlaceholder,
    R3IfBlockBranch, R3LetDeclaration, R3Node, R3SwitchBlock, R3SwitchBlockCase, R3Template,
    R3Visitor, visit_all,
};
use crate::diagnostics::{ErrorCode, ng_error};
use crate::directive::{
    Evaluator, RefKind, StringConsts, Value, class_decorator_config, config_property,
    find_angular_class_decorator, try_unwrap_forward_ref,
};
use crate::pipeline::selector::CssSelector;
use crate::util::DeclaredClass;

/// The identifiers of `deferredImports` that ngtsc's
/// `collectExplicitlyDeferredSymbols` marks: `A` or `forwardRef(() => A)` in an
/// array literal, of a `@defer` block from v22.2.
fn deferred_identifiers<'a>(
    config: &'a ObjectExpression<'a>,
    consts: &StringConsts<'a>,
    version: Option<AngularVersion>,
) -> std::vec::Vec<&'a IdentifierReference<'a>> {
    let mut found = std::vec::Vec::new();
    let mut read = |list: &'a Expression<'a>| {
        let Expression::ArrayExpression(array) = list else { return };
        for element in array.elements.iter().filter_map(|element| element.as_expression()) {
            if let Expression::Identifier(id) =
                try_unwrap_forward_ref(element, Some(consts)).unwrap_or(element)
            {
                found.push(&**id);
            }
        }
    };
    match config_property(config, "deferredImports") {
        Some(list @ Expression::ArrayExpression(_))
            if version.is_some_and(|v| !v.requires_named_deferred_imports()) =>
        {
            read(list);
        }
        Some(Expression::ObjectExpression(blocks))
            if version.is_none_or(|v| v.supports_named_deferred_imports()) =>
        {
            for property in &blocks.properties {
                if let ObjectPropertyKind::ObjectProperty(property) = property
                    && matches!(
                        property.key,
                        PropertyKey::StaticIdentifier(_) | PropertyKey::StringLiteral(_)
                    )
                    && !property.key.is_computed()
                    && !property.shorthand
                {
                    read(&property.value);
                }
            }
        }
        _ => {}
    }
    found
}

/// How often the file uses an import, like ngtsc's `lookupIdentifiersInSourceFile`: not in a type,
/// nor in the shorthands `{A}` and `export {A}`, whose symbol TypeScript takes to be the property
/// or the export.
struct ImportUses<'s> {
    scoping: &'s Scoping,
    symbol: SymbolId,
    /// Whether `extends A` counts (since 22.1.2).
    counts_extends: bool,
    count: usize,
}

impl<'a> Visit<'a> for ImportUses<'_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        let symbol = id
            .reference_id
            .get()
            .and_then(|reference| self.scoping.get_reference(reference).symbol_id());
        self.count += usize::from(symbol == Some(self.symbol));
    }

    fn visit_object_property(&mut self, property: &oxc_ast::ast::ObjectProperty<'a>) {
        if !property.shorthand {
            walk::walk_object_property(self, property);
        }
    }

    fn visit_export_specifier(&mut self, specifier: &oxc_ast::ast::ExportSpecifier<'a>) {
        if specifier.local.span() != specifier.exported.span() {
            walk::walk_export_specifier(self, specifier);
        }
    }

    fn visit_class(&mut self, class: &oxc_ast::ast::Class<'a>) {
        if self.counts_extends {
            walk::walk_class(self, class);
            return;
        }
        for decorator in &class.decorators {
            self.visit_decorator(decorator);
        }
        self.visit_class_body(&class.body);
    }

    fn visit_ts_type(&mut self, _: &oxc_ast::ast::TSType<'a>) {}

    fn visit_ts_class_implements(&mut self, _: &oxc_ast::ast::TSClassImplements<'a>) {}

    fn visit_ts_interface_declaration(&mut self, _: &oxc_ast::ast::TSInterfaceDeclaration<'a>) {}
}

/// What the checks of a component's `deferredImports` need of its file.
pub(super) struct DeferredFile<'s, 'a> {
    #[cfg(feature = "cross_file_elision")]
    pub path: &'s str,
    pub program: &'a Program<'a>,
    pub scoping: &'s Scoping,
    pub classes: &'s [DeclaredClass<'a, 'a>],
    pub consts_of: ConstsOf<'s, 'a>,
    pub version: Option<AngularVersion>,
    pub implicit_standalone: bool,
    #[cfg(feature = "cross_file_elision")]
    pub analyzer: Option<&'s CrossFileAnalyzer>,
}

/// Tells how often the components of the file before this one use an import in the entries of their
/// `imports` that only `@defer` blocks need, or may need: ngtsc doesn't count those either.
pub(super) type EarlierMarks<'s> = &'s dyn Fn(&str) -> usize;

/// NG8014 for each entry of the `deferredImports` of the component `class` whose import
/// declaration ngtsc can't remove (`DeferredSymbolTracker.canDefer`): a name in it is used outside
/// of the `deferredImports` of the file's components.
fn non_removable_imports<'a>(
    file: &DeferredFile<'_, 'a>,
    class: &Class<'a>,
    config: &'a ObjectExpression<'a>,
    earlier: EarlierMarks<'_>,
) -> std::vec::Vec<OxcDiagnostic> {
    let mut marked = None;
    let mut known: std::vec::Vec<(Span, bool)> = std::vec::Vec::new();
    let mut errors = std::vec::Vec::new();
    for id in deferred_identifiers(config, (file.consts_of)(class), file.version) {
        let Some(import) = symbol_of(id, file.scoping).and_then(|symbol| import_of(file, symbol))
        else {
            continue;
        };
        let is_removable = known.iter().find(|(span, _)| *span == import.span).map(|known| known.1);
        let is_removable = is_removable.unwrap_or_else(|| {
            let marked = marked.get_or_insert_with(|| marked_symbols(file));
            let is_removable = can_remove(file, import, marked, earlier);
            known.push((import.span, is_removable));
            is_removable
        });
        if !is_removable {
            let message = "This import contains symbols that are used both inside and outside of \
                           the `@Component.deferredImports` fields in the file. This renders all \
                           these defer imports useless as this import remains and its module is \
                           eagerly loaded. To fix this, make sure that all symbols from the import \
                           are *only* used within `@Component.deferredImports` arrays and there \
                           are no other references to those symbols present in this file.";
            errors.push(
                ng_error(ErrorCode::DeferredDependencyImportedEagerly, message)
                    .with_label(import.span),
            );
        }
    }
    errors
}

/// What the `deferredImports` of the file's standalone components name, each time they do. Those
/// of a component of which that isn't known count too: there is no error for a guess.
fn marked_symbols(file: &DeferredFile<'_, '_>) -> std::vec::Vec<SymbolId> {
    let mut symbols = std::vec::Vec::new();
    for declared in file.classes {
        let class = declared.class;
        let consts = (file.consts_of)(class);
        let config = find_angular_class_decorator(&class.decorators, "Component", consts)
            .and_then(class_decorator_config);
        if let Some(config) = config
            && matches!(
                local_kind(class, consts, file.implicit_standalone),
                Some(LocalKind::Declarable { standalone: Some(true) | None, .. })
            )
        {
            let ids = deferred_identifiers(config, consts, file.version);
            symbols.extend(ids.into_iter().filter_map(|id| symbol_of(id, file.scoping)));
        }
    }
    symbols
}

fn symbol_of(id: &IdentifierReference<'_>, scoping: &Scoping) -> Option<SymbolId> {
    scoping.get_reference(id.reference_id.get()?).symbol_id()
}

/// The declaration that imports `symbol`.
fn import_of<'a>(
    file: &DeferredFile<'_, 'a>,
    symbol: SymbolId,
) -> Option<&'a ImportDeclaration<'a>> {
    file.program.body.iter().find_map(|stmt| {
        let Statement::ImportDeclaration(import) = stmt else { return None };
        import
            .specifiers
            .iter()
            .flatten()
            .any(|specifier| specifier.local().symbol_id() == symbol)
            .then_some(&**import)
    })
}

/// ngtsc's `DeferredSymbolTracker.canDefer`: whether `marked` has every use of every name `import`
/// binds. True for a name ngtsc doesn't look up.
fn can_remove(
    file: &DeferredFile<'_, '_>,
    import: &ImportDeclaration<'_>,
    marked: &[SymbolId],
    earlier: EarlierMarks<'_>,
) -> bool {
    let counts_extends = file.version.is_none_or(|v| v.tracks_extends_of_deferred_imports());
    let specifiers = || import.specifiers.iter().flatten();
    // `extractImportedSymbols` reads the named bindings, and the default one only without those.
    let is_named = |s: &ImportDeclarationSpecifier<'_>| {
        !matches!(s, ImportDeclarationSpecifier::ImportDefaultSpecifier(_))
    };
    let has_named = specifiers().any(is_named);
    specifiers()
        .filter(|specifier| is_named(specifier) || !has_named)
        .filter(|specifier| {
            !matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(s)
                if s.import_kind.is_type())
        })
        .all(|specifier| {
            let local = specifier.local();
            let symbol = local.symbol_id();
            // Another declaration of the name hides which uses are the import's.
            if (file.scoping.symbol_flags(symbol) - oxc_semantic::SymbolFlags::Import).is_value() {
                return true;
            }
            let marks = marked.iter().filter(|marked| **marked == symbol).count();
            let mut uses = ImportUses { scoping: file.scoping, symbol, counts_extends, count: 0 };
            uses.visit_program(file.program);
            let marks = if marks < uses.count { marks + earlier(&local.name) } else { marks };
            marks > 0 && marks >= uses.count
        })
}

/// The class an entry of `imports` or `deferredImports` names, whichever name it goes by.
#[derive(Clone, PartialEq, Eq)]
enum ClassId {
    /// A class of the compiled file, by its span.
    Local(Span),
    /// A class of another file, by the file and its name there. Without the cross-file analysis,
    /// by no file and the name this file has for it.
    Foreign(String, String),
}

/// What an entry of `imports` or `deferredImports` names.
struct ScopeClass {
    id: ClassId,
    name: Option<String>,
    kind: ScopeClassKind,
    /// Whether it is one of the compiled file, whose own errors are reported elsewhere.
    is_local: bool,
}

enum ScopeClassKind {
    /// A component or directive, or a pipe.
    Declarable {
        used_by: Option<CandidateUse>,
        is_component: bool,
        /// `None` when that can't be read.
        standalone: Option<bool>,
    },
    /// With the directives and pipes it exports.
    NgModule(std::vec::Vec<ClassId>),
    /// A class without an Angular decorator.
    Undecorated,
    /// A class that can't be read.
    Unread,
}

impl<'a> DeferredFile<'_, 'a> {
    /// The classes `entry` names.
    fn classes_of(&self, entry: &Value<'a>) -> std::vec::Vec<ScopeClass> {
        let Value::Reference { name, kind } = entry else { return std::vec::Vec::new() };
        if let RefKind::Class(class) = kind {
            return self.local_class(class, entry).into_iter().collect();
        }
        #[cfg(feature = "cross_file_elision")]
        if let Some(analyzer) = self.analyzer {
            let implicit_standalone = self.implicit_standalone;
            let path = std::path::Path::new(self.path);
            return analyzer
                .imported_classes(path, self.program.source_text, entry, implicit_standalone)
                .into_iter()
                .map(|class| self.foreign_class(analyzer, class))
                .collect();
        }
        let RefKind::Import { local, namespace, .. } = kind else { return std::vec::Vec::new() };
        let written = match (namespace, local) {
            (Some(namespace), _) => format!("{namespace}.{name}"),
            (None, Some(local)) => (*local).to_string(),
            (None, None) => return std::vec::Vec::new(),
        };
        vec![ScopeClass {
            id: ClassId::Foreign(String::new(), written),
            name: Some(name.clone()),
            kind: ScopeClassKind::Unread,
            is_local: false,
        }]
    }

    fn local_class(&self, class: &'a Class<'a>, entry: &Value<'a>) -> Option<ScopeClass> {
        let consts = (self.consts_of)(class);
        let kind = match local_kind(class, consts, self.implicit_standalone)? {
            LocalKind::Declarable { kind, standalone } => {
                let (decorator, field) = match kind {
                    "component" => ("Component", "selector"),
                    "directive" => ("Directive", "selector"),
                    _ => ("Pipe", "name"),
                };
                let decorator = find_angular_class_decorator(&class.decorators, decorator, consts);
                let value = decorator
                    .and_then(class_decorator_config)
                    .and_then(|config| config_property(config, field))
                    .and_then(|expr| {
                        let value = Evaluator::new(consts).evaluate(expr).as_str().map(Into::into);
                        value.filter(|_| !consts.is_guess(expr.span()))
                    });
                ScopeClassKind::Declarable {
                    used_by: used_by(value, kind == "pipe"),
                    is_component: kind == "component",
                    standalone,
                }
            }
            LocalKind::NgModule => ScopeClassKind::NgModule(self.local_module_exports(entry)),
            LocalKind::None => ScopeClassKind::Undecorated,
        };
        Some(ScopeClass {
            id: ClassId::Local(class.span),
            name: class.id.as_ref().map(|id| id.name.to_string()),
            kind,
            is_local: true,
        })
    }

    #[cfg(not(feature = "cross_file_elision"))]
    fn local_module_exports(&self, _: &Value<'a>) -> std::vec::Vec<ClassId> {
        std::vec::Vec::new()
    }

    #[cfg(feature = "cross_file_elision")]
    fn local_module_exports(&self, entry: &Value<'a>) -> std::vec::Vec<ClassId> {
        let Some(analyzer) = self.analyzer else { return std::vec::Vec::new() };
        let path = std::path::Path::new(self.path);
        analyzer
            .imported_classes(path, self.program.source_text, entry, self.implicit_standalone)
            .into_iter()
            .flat_map(|class| match class.kind {
                ImportedKind::NgModule { exports } => exports,
                _ => std::vec::Vec::new(),
            })
            .map(|(file, name)| self.id_of(analyzer, file, name))
            .collect()
    }

    /// The id of the class `name` of `file`, which can be the compiled one.
    #[cfg(feature = "cross_file_elision")]
    fn id_of(&self, analyzer: &CrossFileAnalyzer, file: String, name: String) -> ClassId {
        if analyzer.file_key(std::path::Path::new(self.path)) == file {
            // The analysis reads top-level classes only, which come first of their name here.
            let class = self
                .classes
                .iter()
                .find(|declared| declared.class.id.as_ref().is_some_and(|id| *id.name == *name));
            if let Some(declared) = class {
                return ClassId::Local(declared.class.span);
            }
        }
        ClassId::Foreign(file, name)
    }

    #[cfg(feature = "cross_file_elision")]
    fn foreign_class(&self, analyzer: &CrossFileAnalyzer, class: ImportedClass) -> ScopeClass {
        let ImportedClass { file, name, kind } = class;
        let kind = match kind {
            ImportedKind::Directive { is_component, selector, standalone } => {
                let used_by = match selector {
                    DirectiveSelector::Is(selector) => used_by(Some(selector), false),
                    // No template uses it.
                    DirectiveSelector::Missing => {
                        Some(CandidateUse::Selectors(std::vec::Vec::new()))
                    }
                    DirectiveSelector::Unknown => None,
                };
                ScopeClassKind::Declarable { used_by, is_component, standalone }
            }
            ImportedKind::Pipe { name, standalone } => ScopeClassKind::Declarable {
                used_by: used_by(name, true),
                is_component: false,
                standalone,
            },
            ImportedKind::NgModule { exports } => ScopeClassKind::NgModule(
                exports.into_iter().map(|(file, name)| self.id_of(analyzer, file, name)).collect(),
            ),
            ImportedKind::Undecorated => ScopeClassKind::Undecorated,
        };
        let id = self.id_of(analyzer, file, name.clone());
        ScopeClass {
            is_local: matches!(id, ClassId::Local(_)),
            id,
            name: Some(name).filter(|name| name != "default"),
            kind,
        }
    }
}

fn used_by(value: Option<String>, is_pipe: bool) -> Option<CandidateUse> {
    let value = value.filter(|value| !value.trim().is_empty())?;
    Some(CandidateUse::of(&if is_pipe { ClassUse::Pipe(value) } else { ClassUse::Selector(value) }))
}

/// A component's `deferredImports`, with the classes read.
#[derive(Default)]
pub(super) struct DeferredScope {
    /// What is wrong with them, whatever the template is.
    pub errors: std::vec::Vec<OxcDiagnostic>,
    /// Whether ngtsc looks for no other error of the component.
    pub is_final: bool,
    /// Those the template can use. Empty when ngtsc doesn't type-check the component for an error
    /// in one that is not known.
    pub classes: std::vec::Vec<DeferredClass>,
    /// Those that are only there as a guess, for which there is no error.
    pub guessed: std::vec::Vec<DeferredClass>,
}

/// Checks the `deferredImports` of the component `class`, whose metadata `config` is:
///
/// - whether they replace the imports they name. With one that stays, ngtsc stops.
/// - whether `imports` has one of the classes too (`validateNoImportOverlap`).
/// - whether the classes of other files can be deferred (`validateStandaloneImports`; those of this
///   file are in [`standalone_import_errors`](super::class_errors::standalone_import_errors)).
pub(super) fn deferred_scope<'a>(
    file: &DeferredFile<'_, 'a>,
    class: &Class<'a>,
    config: &'a ObjectExpression<'a>,
    named: &NamedImports<'a>,
    earlier: EarlierMarks<'_>,
) -> DeferredScope {
    let errors = non_removable_imports(file, class, config, earlier);
    if !errors.is_empty() {
        return DeferredScope { errors, is_final: true, ..DeferredScope::default() };
    }
    let field = config_property(config, "deferredImports").map_or(class.span, GetSpan::span);
    let mut errors = std::vec::Vec::new();
    let mut classes: std::vec::Vec<(ClassId, DeferredClass)> = std::vec::Vec::new();
    let mut guessed: std::vec::Vec<(ClassId, DeferredClass)> = std::vec::Vec::new();
    // ngtsc has the classes `imports` brings in before it looks for one of `deferredImports`.
    let eager: std::vec::Vec<ClassId> = named
        .imports
        .iter()
        .flat_map(|entry| file.classes_of(&entry.value))
        .flat_map(|class| {
            let mut ids = vec![class.id];
            if let ScopeClassKind::NgModule(exports) = class.kind {
                ids.extend(exports);
            }
            ids
        })
        .collect();
    let mut is_known = true;
    let mut overlap = None;
    let mut unusable = std::vec::Vec::new();
    for entry in &named.deferred {
        let span = entry.origin.unwrap_or(field);
        let key = deferred_key(&entry.value);
        for class in file.classes_of(&entry.value) {
            let mut read = classes.iter_mut().chain(&mut guessed);
            if let Some((_, known)) = read.find(|(id, _)| *id == class.id) {
                known.blocks.extend(entry.block.clone().filter(|b| !known.blocks.contains(b)));
                known.keys.extend(key.clone());
                continue;
            }
            let (used_by, is_component) = match class.kind {
                // One that isn't known here is, or ngtsc has an error for the class.
                ScopeClassKind::Declarable {
                    standalone: Some(true) | None,
                    used_by,
                    is_component,
                } => (used_by, is_component),
                ScopeClassKind::Unread => (None, false),
                _ if entry.is_guess => continue,
                // For a class of another file ngtsc names the NgModule that declares it, which
                // the project's index will tell.
                ScopeClassKind::Declarable { .. } => {
                    is_known = false;
                    continue;
                }
                ScopeClassKind::NgModule(_) | ScopeClassKind::Undecorated => {
                    if !class.is_local {
                        unusable.push(
                            ng_error(
                                ErrorCode::ComponentUnknownDeferredImport,
                                "Component deferred imports must be standalone components, \
                                 directives or pipes.",
                            )
                            .with_label(span),
                        );
                    }
                    continue;
                }
            };
            if overlap.is_none() && !entry.is_guess && eager.contains(&class.id) {
                overlap = Some(overlap_error(class.name.as_deref(), span));
            }
            let blocks = entry.block.clone().into_iter().collect();
            let keys = key.clone().into_iter().collect();
            let deferred = DeferredClass { name: class.name, keys, used_by, is_component, blocks };
            let list = if entry.is_guess { &mut guessed } else { &mut classes };
            list.push((class.id, deferred));
        }
    }
    errors.extend(overlap);
    errors.extend(unusable);
    if !is_known {
        classes.clear();
        guessed.clear();
    }
    let without_ids = |classes: std::vec::Vec<(ClassId, DeferredClass)>| {
        classes.into_iter().map(|(_, class)| class).collect()
    };
    DeferredScope {
        errors,
        is_final: false,
        classes: without_ids(classes),
        guessed: without_ids(guessed),
    }
}

/// A class or pipe in `deferredImports`.
pub(super) struct DeferredClass {
    /// The name of the class.
    pub name: Option<String>,
    /// What the metadata calls it ([`deferred_key`]), for each entry that names it.
    pub keys: std::vec::Vec<String>,
    /// How the template uses it: `None` when that is not known.
    pub used_by: Option<CandidateUse>,
    pub is_component: bool,
    /// The `@defer` blocks that load it. From v22.2.
    pub blocks: std::vec::Vec<String>,
}

/// How a template uses the `deferredImports` classes of its component.
#[derive(Default)]
pub(super) struct DeferredUses<'a> {
    /// The classes whose use is known, in the order that ngtsc has them in, each by one name.
    pub candidates: std::vec::Vec<Candidate<'a>>,
    /// Every name of theirs, with that one.
    names: std::vec::Vec<(String, Ident<'a>)>,
}

impl<'a> DeferredUses<'a> {
    /// `lazy` has the names whose import `@defer` can load. The last one of a class counts
    /// (`registerDeferrableCandidate`).
    pub fn new(
        allocator: &'a Allocator,
        classes: std::vec::Vec<DeferredClass>,
        lazy: &[Ident<'a>],
        version: Option<AngularVersion>,
    ) -> Self {
        let mut uses = Self::default();
        for class in classes {
            let Some(used_by) = class.used_by else { continue };
            let last =
                class.keys.iter().rev().find(|key| lazy.iter().any(|name| name.as_str() == **key));
            let Some(name) = last.or(class.keys.first()) else { continue };
            let name = Ident::from(allocator.alloc_str(name));
            uses.names.extend(class.keys.into_iter().map(|key| (key, name)));
            uses.candidates.push((name, used_by));
        }
        order_candidates(&mut uses.candidates, 0, version);
        uses
    }

    /// The name of the class that the component calls `key`, when its use is known.
    pub fn known(&self, key: &str) -> Option<Ident<'a>> {
        self.names.iter().find(|(name, _)| name == key).map(|(_, known)| *known)
    }
}

/// NG8014 (`validateNoImportOverlap`) for the class `name`, which both `imports` and
/// `deferredImports` bring in.
fn overlap_error(name: Option<&str>, span: Span) -> OxcDiagnostic {
    let class =
        name.map_or_else(|| "One of the dependencies".to_string(), |name| format!("The `{name}`"));
    let message = format!(
        "`{class}` is imported via both `@Component.imports` and `@Component.deferredImports`. To \
         fix this, make sure that dependencies are imported only once."
    );
    ng_error(ErrorCode::DeferredDependencyImportedEagerly, message).with_label(span)
}

/// How ngtsc checks where the template uses a deferred class.
#[derive(Clone, Copy)]
pub(super) struct UseCheck {
    /// Whether the version loads the classes of each `@defer` block by its name (v22.2).
    pub is_by_block: bool,
    /// Whether ngtsc type-checks the content of an `<ng-template>` and of a control flow block:
    /// `checkTemplateBodies` and `checkControlFlowBodies` in its type-checking configuration.
    pub checks_bodies: bool,
}

/// NG8013 and NG8012: each use of one of the `classes` in the template `nodes` that no `@defer`
/// block loads it for, with where it is in the template.
pub(super) fn eager_uses<'a>(
    nodes: &[R3Node<'a>],
    classes: &[DeferredClass],
    check: UseCheck,
) -> std::vec::Vec<(Span, OxcDiagnostic)> {
    if classes.is_empty() {
        return std::vec::Vec::new();
    }
    let mut finder = EagerUses {
        classes,
        check,
        blocks: std::vec::Vec::new(),
        is_checked: true,
        is_selectorless: false,
        pipes: std::vec::Vec::new(),
        errors: std::vec::Vec::new(),
    };
    visit_all(&mut finder, nodes);
    // Before v22.2 ngtsc asks whether the template uses the pipe outside of `@defer` anywhere
    // (`getEagerlyUsedPipes`), and then reports each use.
    if !check.is_by_block {
        let is_eager =
            |class: usize| finder.pipes.iter().any(|p| p.class == class && !p.is_deferred);
        for pipe in finder.pipes.iter().filter(|pipe| pipe.is_checked && is_eager(pipe.class)) {
            let error = ng_error(
                ErrorCode::DeferredPipeUsedEagerly,
                format!(
                    "Pipe '{0}' was imported  via `@Component.deferredImports`, but was used \
                     outside of a `@defer` block in a template. To fix this, either use the '{0}' \
                     pipe inside of a `@defer` block or import this dependency using the \
                     `@Component.imports` field.",
                    pipe.name
                ),
            );
            finder.errors.push((pipe.span, error));
        }
    }
    if finder.is_selectorless { std::vec::Vec::new() } else { finder.errors }
}

/// A use of a deferred pipe, for the check before v22.2.
struct PipeUse {
    class: usize,
    name: String,
    span: Span,
    is_deferred: bool,
    is_checked: bool,
}

struct EagerUses<'c, 'a> {
    classes: &'c [DeferredClass],
    check: UseCheck,
    /// The names of the `@defer` blocks whose main content this is, the innermost last.
    blocks: std::vec::Vec<Option<Ident<'a>>>,
    /// Whether ngtsc type-checks the content.
    is_checked: bool,
    is_selectorless: bool,
    pipes: std::vec::Vec<PipeUse>,
    errors: std::vec::Vec<(Span, OxcDiagnostic)>,
}

/// Where a class is used that it isn't loaded for.
enum Misuse<'s> {
    Outside,
    /// In a `@defer` block with this name.
    Block(&'s str),
}

impl EagerUses<'_, '_> {
    fn misuse(&self, class: &DeferredClass) -> Option<Misuse<'_>> {
        let Some(innermost) = self.blocks.last() else { return Some(Misuse::Outside) };
        if !self.check.is_by_block || class.blocks.is_empty() {
            return None;
        }
        let is_loaded = self
            .blocks
            .iter()
            .flatten()
            .any(|name| class.blocks.iter().any(|block| block == name.as_str()));
        (!is_loaded).then(|| Misuse::Block(innermost.as_ref().map_or("unnamed", |name| name)))
    }

    /// `node` is an element, or the template `<ng-template>` or `*foo` is.
    fn check_node(&mut self, node: &CssSelector, name: &str, span: Span, is_element: bool) {
        // Before v22.2 only elements are checked.
        if !self.is_checked || !(is_element || self.check.is_by_block) {
            return;
        }
        let mut errors = std::vec::Vec::new();
        for class in self.classes {
            let Some(CandidateUse::Selectors(selectors)) = &class.used_by else { continue };
            if !selectors.iter().any(|selector| selector.matches(node)) {
                continue;
            }
            let Some(misuse) = self.misuse(class) else { continue };
            if !self.check.is_by_block {
                errors.push(format!(
                    "Element '{name}' contains a component or a directive that was imported  via \
                     `@Component.deferredImports`, but the element itself is located outside of a \
                     `@defer` block in a template. To fix this, either use the '{name}' element \
                     inside of a `@defer` block or import referenced component/directive \
                     dependency using the \
                     `@Component.imports` field."
                ));
                break;
            }
            let (kind, usage) =
                if class.is_component { ("Component", "as") } else { ("Directive", "on") };
            let class_name = class.name.as_deref().unwrap_or_default();
            let start = format!(
                "{kind} '{class_name}' (used {usage} element '{name}') was imported via \
                 `@Component.deferredImports`"
            );
            errors.push(match misuse {
                Misuse::Outside => format!(
                    "{start}, but was used outside of a `@defer` block in a template. To fix this, \
                     either use the '{name}' element inside of a `@defer` block or import \
                     '{class_name}' using the `@Component.imports` field."
                ),
                Misuse::Block(block) => format!(
                    "{start} under block '{}', but is used in a `@defer` block configured for \
                     '{block}'. To fix this, add '{class_name}' to 'deferredImports.{block}'.",
                    class.blocks.join(", ")
                ),
            });
        }
        self.errors.extend(
            errors
                .into_iter()
                .map(|error| (span, ng_error(ErrorCode::DeferredDirectiveUsedEagerly, error))),
        );
    }

    fn check_pipes(&mut self, expr: &AngularExpression<'_>) {
        visit_pipes(expr, &mut |pipe| {
            // ngtsc has the last pipe with the name.
            let class = self.classes.iter().rposition(
                |class| matches!(&class.used_by, Some(CandidateUse::Pipe(name)) if name == pipe.name.as_str()),
            );
            let Some(index) = class else { return };
            let class = &self.classes[index];
            let name = pipe.name.as_str();
            let span = Span::new(pipe.name_span.start, pipe.name_span.end);
            if !self.check.is_by_block {
                self.pipes.push(PipeUse {
                    class: index,
                    name: name.to_string(),
                    span,
                    is_deferred: !self.blocks.is_empty(),
                    is_checked: self.is_checked,
                });
                return;
            }
            if !self.is_checked {
                return;
            }
            let Some(misuse) = self.misuse(class) else { return };
            let start = format!("Pipe '{name}' was imported via `@Component.deferredImports`");
            let message = match misuse {
                Misuse::Outside => format!(
                    "{start}, but was used outside of a `@defer` block in a template. To fix this, \
                     either use the '{name}' pipe inside of a `@defer` block or import this \
                     dependency using the `@Component.imports` field."
                ),
                Misuse::Block(block) => format!(
                    "{start} under block '{}', but is used in a `@defer` block configured for \
                     '{block}'. To fix this, add '{name}' to 'deferredImports.{block}'.",
                    class.blocks.join(", ")
                ),
            };
            self.errors.push((span, ng_error(ErrorCode::DeferredPipeUsedEagerly, message)));
        });
    }

    /// Runs `visit` for content that ngtsc checks only with `checks_bodies`.
    fn in_body(&mut self, visit: impl FnOnce(&mut Self)) {
        let is_checked = self.is_checked;
        self.is_checked &= self.check.checks_bodies;
        visit(self);
        self.is_checked = is_checked;
    }
}

impl<'a> R3Visitor<'a> for EagerUses<'_, 'a> {
    fn visit_element(&mut self, element: &R3Element<'a>) {
        self.is_selectorless |= !element.directives.is_empty();
        let selector =
            element_selector(&element.name, &element.attributes, &element.inputs, &element.outputs);
        self.check_node(&selector, &element.name, element.start_source_span, true);
        self.visit_element_children(element);
    }

    fn visit_template(&mut self, template: &R3Template<'a>) {
        self.is_selectorless |= !template.directives.is_empty();
        let name = template.tag_name.as_deref().unwrap_or("ng-template");
        self.check_node(&template_selector(template), name, template.start_source_span, false);
        // ngtsc type-checks an input of the template only when a directive has it, which isn't
        // known here: a pipe in one gives no error, but is a use.
        let is_checked = std::mem::replace(&mut self.is_checked, false);
        for input in &template.inputs {
            self.check_pipes(&input.value);
        }
        for attribute in &template.template_attrs {
            if let crate::ast::r3::R3TemplateAttr::Bound(attribute) = attribute {
                self.check_pipes(&attribute.value);
            }
        }
        self.is_checked = is_checked;
        self.in_body(|this| visit_all(this, &template.children));
    }

    fn visit_bound_text(&mut self, text: &R3BoundText<'a>) {
        self.check_pipes(&text.value);
    }

    fn visit_bound_attribute(&mut self, attribute: &R3BoundAttribute<'a>) {
        self.check_pipes(&attribute.value);
    }

    fn visit_bound_event(&mut self, event: &R3BoundEvent<'a>) {
        self.check_pipes(&event.handler);
    }

    fn visit_icu(&mut self, icu: &R3Icu<'a>) {
        for (_, var) in &icu.vars {
            self.check_pipes(&var.value);
        }
        for (_, placeholder) in &icu.placeholders {
            if let R3IcuPlaceholder::BoundText(text) = placeholder {
                self.check_pipes(&text.value);
            }
        }
    }

    fn visit_if_block_branch(&mut self, branch: &R3IfBlockBranch<'a>) {
        if let Some(expression) = &branch.expression {
            self.check_pipes(expression);
        }
        self.in_body(|this| visit_all(this, &branch.children));
    }

    fn visit_for_loop_block(&mut self, block: &R3ForLoopBlock<'a>) {
        self.check_pipes(&block.expression.ast);
        self.check_pipes(&block.track_by.ast);
        self.in_body(|this| {
            visit_all(this, &block.children);
            if let Some(empty) = &block.empty {
                this.visit_for_loop_block_empty(empty);
            }
        });
    }

    fn visit_switch_block(&mut self, block: &R3SwitchBlock<'a>) {
        self.check_pipes(&block.expression);
        for group in &block.groups {
            for case in &group.cases {
                self.visit_switch_block_case(case);
            }
            self.in_body(|this| visit_all(this, &group.children));
        }
    }

    fn visit_switch_block_case(&mut self, case: &R3SwitchBlockCase<'a>) {
        if let Some(expression) = &case.expression {
            self.check_pipes(expression);
        }
    }

    fn visit_boundary_block(&mut self, block: &R3BoundaryBlock<'a>) {
        self.in_body(|this| {
            visit_all(this, &block.children);
            for error in &block.error_blocks {
                this.visit_boundary_error_block(error);
            }
        });
    }

    fn visit_boundary_error_block(&mut self, block: &R3BoundaryErrorBlock<'a>) {
        if let Some(expression) = &block.expression {
            self.check_pipes(expression);
        }
        visit_all(self, &block.children);
    }

    fn visit_let_declaration(&mut self, declaration: &R3LetDeclaration<'a>) {
        self.check_pipes(&declaration.value);
    }

    fn visit_deferred_block(&mut self, block: &R3DeferredBlock<'a>) {
        for triggers in [&block.triggers, &block.prefetch_triggers, &block.hydrate_triggers] {
            if let Some(when) = &triggers.when {
                self.check_pipes(&when.value);
            }
        }
        self.blocks.push(block.defined_name);
        visit_all(self, &block.children);
        self.blocks.pop();
        if let Some(placeholder) = &block.placeholder {
            self.visit_deferred_block_placeholder(placeholder);
        }
        if let Some(loading) = &block.loading {
            self.visit_deferred_block_loading(loading);
        }
        if let Some(error) = &block.error {
            self.visit_deferred_block_error(error);
        }
    }

    fn visit_component(&mut self, _: &R3Component<'a>) {
        self.is_selectorless = true;
    }
}
