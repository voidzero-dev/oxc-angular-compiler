//! The errors of ngtsc's NgModule scopes (`LocalModuleScopeRegistry`) and of
//! the `providers` of a class (`getProviderDiagnostics`), which it finds once
//! every class is analyzed.
//!
//! ngtsc reads the classes an NgModule names through the whole program. Here
//! only the classes of the file itself are known. One of another file is taken
//! to be right, and so is what depends on it: whether an NgModule may export a
//! class that one of its imports could have brought in.

use oxc_ast::ast::{Class, Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_span::{GetSpan, Span};
use rustc_hash::{FxHashMap, FxHashSet};

use super::class_errors::{
    ConstsOf, LocalImport, LocalKind, local_kind, not_standalone_error, reference_origin,
    written_elements,
};
use super::decorator_errors::{ModuleLists, class_node_span, ng_module_errors, primary_decorator};
use crate::diagnostics::{ErrorCode, ng_error};
use crate::directive::{
    Evaluator, RefKind, StringConsts, Value, class_decorator_config, config_property,
    find_angular_class_decorator, registers_injectable,
};
use crate::util::{DeclaredClass, find_constructor};

/// The scopes of the NgModules a file declares.
pub(super) struct ModuleScopes<'a> {
    modules: std::vec::Vec<Module<'a>>,
    /// The index in `modules` of each NgModule class, by its span.
    indices: FxHashMap<Span, usize>,
    /// The NgModules that declare a class, by its span: their indices, and where
    /// each names it.
    declared_in: FxHashMap<Span, std::vec::Vec<(usize, Span)>>,
    /// Whether the scopes of `modules` are computed.
    is_computed: bool,
}

struct Module<'a> {
    class: &'a Class<'a>,
    lists: ModuleLists<'a>,
    /// `None` until it's computed.
    scope: Option<Scope>,
    in_progress: bool,
}

/// ngtsc's `LocalModuleScope`, with the classes of this file only.
#[derive(Default)]
struct Scope {
    errors: std::vec::Vec<OxcDiagnostic>,
    is_poisoned: bool,
    /// Whether it has something this file doesn't show.
    is_open: bool,
    exported: FxHashSet<Span>,
}

/// What an entry of a list is.
enum Entry {
    Module(usize),
    Declarable {
        kind: &'static str,
        standalone: bool,
    },
    /// A class with no such decorator.
    Plain,
    /// A class that ngtsc doesn't analyze.
    Unknown,
}

impl<'a> ModuleScopes<'a> {
    pub(super) fn new(classes: &[DeclaredClass<'a, 'a>], consts_of: ConstsOf<'_, 'a>) -> Self {
        let mut scopes = Self {
            modules: std::vec::Vec::new(),
            indices: FxHashMap::default(),
            declared_in: FxHashMap::default(),
            is_computed: false,
        };
        for site in classes {
            let class = site.class;
            let consts = consts_of(class);
            let Ok(Some(("NgModule", decorator))) = primary_decorator(class, consts) else {
                continue;
            };
            if consts.failed_classes().primary.contains(&class.span) {
                continue;
            }
            let config = class_decorator_config(decorator);
            if config.is_some_and(|config| config_property(config, "jit").is_some()) {
                continue;
            }
            let Ok((_, lists)) = ng_module_errors(class, decorator, consts, |_| false) else {
                continue;
            };
            let index = scopes.modules.len();
            let declarations = config.and_then(|config| config_property(config, "declarations"));
            for declared in &lists.declarations.classes {
                let modules = scopes.declared_in.entry(declared.class.span).or_default();
                if modules.iter().all(|(other, _)| *other != index) {
                    // For a class that comes from a list declared elsewhere, the
                    // NgModule's name.
                    let is_written = declarations.is_none_or(|expr| expr.span() != declared.origin);
                    let name = class.id.as_ref().map_or(class.span, |id| id.span);
                    modules.push((index, if is_written { declared.origin } else { name }));
                }
            }
            scopes.indices.insert(class.span, index);
            scopes.modules.push(Module { class, lists, scope: None, in_progress: false });
        }
        scopes
    }

    /// NG6007 for a component, directive or pipe that several NgModules declare.
    pub(super) fn duplicate_declaration_error(
        &self,
        class: &'a Class<'a>,
        kind: &str,
    ) -> Option<OxcDiagnostic> {
        let modules = self.declared_in.get(&class.span).filter(|modules| modules.len() > 1)?;
        let id = class.id.as_ref()?;
        let name = id.name;
        let labels = modules.iter().map(|(index, origin)| {
            let module = self.modules[*index].class.id.as_ref().map_or("", |id| id.name.as_str());
            origin.label(format!(
                "'{name}' is listed in the declarations of the NgModule '{module}'."
            ))
        });
        Some(
            ng_error(
                ErrorCode::NgmoduleDeclarationNotUnique,
                format!("The {kind} '{name}' is declared by more than one NgModule."),
            )
            .with_label(id.span)
            .and_labels(labels),
        )
    }

    /// The errors of the scope of the NgModule `class`, or else, when it
    /// declares a directive without a selector, only NG2004 for that one.
    pub(super) fn module_errors(
        &mut self,
        class: &'a Class<'a>,
        classes: &[DeclaredClass<'a, 'a>],
        consts_of: ConstsOf<'_, 'a>,
        implicit_standalone: bool,
    ) -> Result<std::vec::Vec<OxcDiagnostic>, OxcDiagnostic> {
        let Some(&index) = self.indices.get(&class.span) else {
            return Ok(std::vec::Vec::new());
        };
        // ngtsc computes the scopes on demand, for one class after the other: the
        // order decides which NgModule of a cycle has the error.
        let uncomputed = if self.is_computed { &[] } else { classes };
        self.is_computed = true;
        for site in uncomputed {
            let class = site.class;
            let module = match self.declared_in.get(&class.span) {
                _ if self.indices.contains_key(&class.span) => self.indices[&class.span],
                Some(modules) if modules.len() == 1 => modules[0].0,
                _ => continue,
            };
            self.compute(module, classes, consts_of, implicit_standalone);
        }
        let module = &self.modules[index];
        let Some(scope) = &module.scope else { return Ok(std::vec::Vec::new()) };
        if !scope.is_poisoned {
            for declared in &module.lists.declarations.classes {
                let class = declared.class;
                let consts = consts_of(class);
                let decorator =
                    find_angular_class_decorator(&class.decorators, "Directive", consts);
                let has_selector = decorator.is_none_or(|decorator| {
                    class_decorator_config(decorator)
                        .is_some_and(|config| config_property(config, "selector").is_some())
                });
                if !has_selector {
                    let name = class.id.as_ref().map_or("", |id| id.name.as_str());
                    return Err(ng_error(
                        ErrorCode::DirectiveMissingSelector,
                        format!("Directive {name} has no selector, please add it!"),
                    )
                    .with_label(class_node_span(class, consts)));
                }
            }
        }
        Ok(scope.errors.clone())
    }

    fn entry(
        &self,
        class: &'a Class<'a>,
        consts_of: ConstsOf<'_, 'a>,
        implicit_standalone: bool,
    ) -> Entry {
        if let Some(index) = self.indices.get(&class.span) {
            return Entry::Module(*index);
        }
        match local_kind(class, consts_of(class), implicit_standalone) {
            Some(LocalKind::Declarable { kind, standalone }) => {
                Entry::Declarable { kind, standalone }
            }
            Some(LocalKind::None) => Entry::Plain,
            Some(LocalKind::NgModule) | None => Entry::Unknown,
        }
    }

    /// `LocalModuleScopeRegistry.getScopeOfModuleReference`: `false` for an
    /// NgModule whose scope is being computed (a cycle).
    fn compute(
        &mut self,
        index: usize,
        classes: &[DeclaredClass<'a, 'a>],
        consts_of: ConstsOf<'_, 'a>,
        implicit_standalone: bool,
    ) -> bool {
        let module = &mut self.modules[index];
        if module.scope.is_some() {
            return true;
        }
        if std::mem::replace(&mut module.in_progress, true) {
            return false;
        }
        let module_class = module.class;
        let lists = std::mem::take(&mut module.lists);
        let mut scope = Scope { is_open: lists.imports.has_others, ..Scope::default() };
        let mut compilation = FxHashSet::default();
        scope.is_poisoned = lists
            .declarations
            .classes
            .iter()
            .any(|declared| self.declared_in[&declared.class.span].len() > 1);

        for import in &lists.imports.classes {
            match self.entry(import.class, consts_of, implicit_standalone) {
                Entry::Module(imported) => {
                    let module = (imported, import);
                    if self.compute(imported, classes, consts_of, implicit_standalone) {
                        self.add_module(&mut scope, module, "import", &mut compilation);
                    } else {
                        scope.add_error(cycle_error(import.class, "import"));
                    }
                }
                Entry::Declarable { standalone: true, .. } => {
                    compilation.insert(import.class.span);
                }
                Entry::Declarable { kind, .. } => {
                    let error = not_standalone_error(import, kind, classes, consts_of);
                    scope.errors.extend(error);
                    scope.is_poisoned = true;
                }
                Entry::Plain => scope.add_error(invalid_reference(import, "import")),
                Entry::Unknown => scope.is_open = true,
            }
        }

        for declared in &lists.declarations.classes {
            let name = declared.class.id.as_ref().map_or("", |id| id.name.as_str());
            match self.entry(declared.class, consts_of, implicit_standalone) {
                Entry::Declarable { kind, standalone: true } => {
                    let message = format!(
                        "{} {name} is standalone, and cannot be declared in an NgModule. Did you \
                         mean to import it instead?",
                        capitalized(kind)
                    );
                    scope.add_error(
                        ng_error(ErrorCode::NgmoduleDeclarationIsStandalone, message)
                            .with_label(declared.origin),
                    );
                }
                Entry::Declarable { .. } => {
                    compilation.insert(declared.class.span);
                }
                Entry::Plain | Entry::Module(_) => {
                    let module = module_class.id.as_ref().map_or("", |id| id.name.as_str());
                    let message = format!(
                        "The class '{name}' is listed in the declarations of the NgModule \
                         '{module}', but is not a directive, a component, or a pipe. Either remove \
                         it from the NgModule's declarations, or add an appropriate Angular \
                         decorator."
                    );
                    let id = declared.class.id.as_ref().map_or(declared.class.span, |id| id.span);
                    scope.add_error(
                        ng_error(ErrorCode::NgmoduleInvalidDeclaration, message)
                            .with_label(declared.origin)
                            .and_label(id.label(format!("'{name}' is declared here."))),
                    );
                }
                Entry::Unknown => scope.is_open = true,
            }
        }

        for export in &lists.exports.classes {
            match self.entry(export.class, consts_of, implicit_standalone) {
                Entry::Module(exported) => {
                    if self.compute(exported, classes, consts_of, implicit_standalone) {
                        let mut dependencies = std::mem::take(&mut scope.exported);
                        let module = (exported, export);
                        self.add_module(&mut scope, module, "export", &mut dependencies);
                        scope.exported = dependencies;
                    } else {
                        scope.add_error(cycle_error(export.class, "export"));
                    }
                }
                Entry::Plain => scope.add_error(invalid_reference(export, "export")),
                Entry::Declarable { standalone, .. } => {
                    if compilation.contains(&export.class.span) {
                        scope.exported.insert(export.class.span);
                    } else if !scope.is_open {
                        let message = if standalone {
                            "Can't be exported from this NgModule, as it must be imported first"
                        } else {
                            "Can't be exported from this NgModule, as it must be either declared \
                             by this NgModule, or imported here via its NgModule first"
                        };
                        scope.add_error(
                            ng_error(ErrorCode::NgmoduleInvalidReexport, message)
                                .with_label(export.origin),
                        );
                    }
                }
                Entry::Unknown => scope.is_open = true,
            }
        }
        scope.is_open |= lists.exports.has_others;

        let module = &mut self.modules[index];
        module.lists = lists;
        module.scope = Some(scope);
        true
    }

    /// Adds what the NgModule `imported` exports to `dependencies`.
    fn add_module(
        &self,
        scope: &mut Scope,
        (index, reference): (usize, &LocalImport<'a>),
        list: &str,
        dependencies: &mut FxHashSet<Span>,
    ) {
        let Some(module) = &self.modules[index].scope else { return };
        if module.is_poisoned {
            let message = format!(
                "This {list} contains errors, which may affect components that depend on this \
                 NgModule."
            );
            scope.add_error(ng_error(list_code(list), message).with_label(reference.origin));
        }
        scope.is_open |= module.is_open;
        dependencies.extend(&module.exported);
    }
}

impl Scope {
    fn add_error(&mut self, error: OxcDiagnostic) {
        self.errors.push(error);
        self.is_poisoned = true;
    }
}

fn list_code(list: &str) -> ErrorCode {
    if list == "import" {
        ErrorCode::NgmoduleInvalidImport
    } else {
        ErrorCode::NgmoduleInvalidExport
    }
}

fn cycle_error(module: &Class<'_>, list: &str) -> OxcDiagnostic {
    ng_error(list_code(list), format!("NgModule \"{list}\" field contains a cycle"))
        .with_label(module.id.as_ref().map_or(module.span, |id| id.span))
}

/// ngtsc's `invalidRef`.
fn invalid_reference(reference: &LocalImport<'_>, list: &str) -> OxcDiagnostic {
    let class = reference.class;
    let (name, span) = class.id.as_ref().map_or(("", class.span), |id| (id.name.as_str(), id.span));
    let (target, annotation) = if list == "import" {
        ("NgModule", "@NgModule")
    } else {
        ("NgModule, Component, Directive, or Pipe", "Angular")
    };
    ng_error(list_code(list), format!("'{name}' does not appear to be an {target} class."))
        .with_label(reference.origin)
        .and_label(span.label(format!("Is it missing an {annotation} annotation?")))
}

/// `Component` for `component`.
pub(super) fn capitalized(kind: &str) -> &'static str {
    match kind {
        "component" => "Component",
        "directive" => "Directive",
        _ => "Pipe",
    }
}

/// NG2005 for each class of this file in the providers `expr` that has a
/// constructor with parameters but no Angular decorator, so no `ɵfac`
/// (`resolveProvidersRequiringFactory` and `getProviderDiagnostics`).
pub(super) fn provider_errors<'a>(
    expr: &'a Expression<'a>,
    consts: &StringConsts<'a>,
) -> std::vec::Vec<OxcDiagnostic> {
    struct Check<'c, 'a> {
        consts: &'c StringConsts<'a>,
        evaluator: Evaluator<'c, 'a>,
        providers: Span,
        errors: std::vec::Vec<OxcDiagnostic>,
    }
    impl<'a> Check<'_, 'a> {
        fn check(&mut self, value: &Value<'a>, written: Option<&'a Expression<'a>>) {
            let (class, written) = match value {
                Value::Array(values) => {
                    let elements = written
                        .map(|written| written_elements(written, &self.evaluator))
                        .filter(|elements| elements.len() == values.len());
                    for (index, value) in values.iter().enumerate() {
                        self.check(value, elements.as_ref().and_then(|elements| elements[index]));
                    }
                    return;
                }
                Value::Reference { kind: RefKind::Class(class), .. } => (*class, written),
                value => match value.prop("useClass") {
                    Some(use_class) if value.prop("deps").is_none() => match &use_class.value {
                        Value::Reference { kind: RefKind::Class(class), .. } => {
                            // Written here, or in a constant this names.
                            let is_literal = written.is_some_and(|expr| {
                                matches!(expr, Expression::ObjectExpression(_))
                            });
                            (*class, use_class.expr.filter(|_| is_literal))
                        }
                        _ => return,
                    },
                    _ => return,
                },
            };
            let has_params = find_constructor(class).is_some_and(|ctor| {
                !ctor.value.params.items.is_empty() || ctor.value.params.rest.is_some()
            });
            let Some(id) = &class.id else { return };
            if !has_params || registers_injectable(class, self.consts) {
                return;
            }
            let name = id.name;
            let message = format!(
                "The class '{name}' cannot be created via dependency injection, as it does not \
                 have an Angular decorator. This will result in an error at runtime.\n\nEither add \
                 the @Injectable() decorator to '{name}', or configure a different provider (such \
                 as a provider with 'useFactory')."
            );
            let origin = written.and_then(|written| reference_origin(written, self.consts));
            self.errors.push(
                ng_error(ErrorCode::UndecoratedProvider, message)
                    .with_label(origin.unwrap_or(self.providers))
                    .and_label(
                        class_node_span(class, self.consts)
                            .label(format!("'{name}' is declared here.")),
                    ),
            );
        }
    }
    let evaluator = Evaluator::this_file(consts);
    let value = evaluator.evaluate(expr);
    if !matches!(value, Value::Array(_)) {
        return std::vec::Vec::new();
    }
    let mut check =
        Check { consts, evaluator, providers: expr.span(), errors: std::vec::Vec::new() };
    check.check(&value, Some(expr));
    check.errors
}
