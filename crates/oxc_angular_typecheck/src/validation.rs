//! Finds the entries of a component's `imports` that its template does not use, and calls of
//! `input()` and the like where they have no meaning.
//!
//! Ports `ngtsc/validation/src/source_file_validator.ts` and
//! `ngtsc/validation/src/rules/unused_standalone_imports_rule.ts`. The other two rules need no types
//! and no scopes: `oxc_angular_compiler::validation` has them.

use std::sync::Arc;

use oxc_allocator::Allocator;
use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_binder::t2_binder::R3BoundTarget;
use oxc_angular_compiler::AngularVersion;
use oxc_angular_compiler::directive::collect_string_consts;
use oxc_angular_compiler::parser::source_fits;
use oxc_angular_compiler::validation::{
    initializer_api_usage_errors_with_semantic, initializer_api_usage_needs_semantic,
};
use oxc_angular_project::ids::ClassId;
use oxc_angular_project::reference::Reference;
use oxc_angular_project::registry::Registry;
use oxc_ast::ast::{
    Declaration, Expression, IdentifierReference, ObjectProperty, Program, Statement,
    VariableDeclaration,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::{GetSpan, SourceType, Span};
use rustc_hash::FxHashSet;
use tsrs_scanner::is_valid_identifier;

use crate::diagnostic::{Category, Diagnostic, Location, ng_error_code};
use crate::errors::code;
use crate::source_text::SourceText;

/// The `imports` of a standalone component whose template was bound.
#[derive(Clone, Debug)]
pub struct StandaloneImports<'c> {
    /// The name of the component.
    pub component: &'c str,
    /// The name of the property that has the list. `None` if it is not a property assignment.
    pub property: Option<SourceRange>,
    /// The expression of the list.
    pub list: SourceRange,
    /// The classes that it evaluates to.
    pub imports: Vec<StandaloneImport<'c>>,
}

/// A class in the `imports` of a component.
#[derive(Clone, Debug)]
pub struct StandaloneImport<'c> {
    /// Its name where it is declared.
    pub name: &'c str,
    /// Whether it is a standalone directive, component or pipe that the template does not use.
    /// An NgModule is never unused.
    pub is_unused: bool,
    /// The identifier of it in the list (`Reference.getIdentityInExpression`).
    pub in_list: Option<SourceRange>,
    /// The first identifier of it in the file (`Reference.getIdentityIn`).
    pub in_file: Option<Identity>,
}

/// An identifier outside of the list of `imports`.
#[derive(Clone, Copy, Debug)]
pub struct Identity {
    /// Where it is.
    pub span: SourceRange,
    /// Whether the variable statement around it is exported; `None` if there is none.
    pub is_exported: Option<bool>,
}

impl StandaloneImport<'_> {
    /// `isPotentialSharedReference`: whether it *might* be coming from a shared imports array.
    fn is_potential_shared_reference(&self) -> bool {
        // If the reference is defined directly in the `imports` array, it cannot be shared.
        if self.in_list.is_some() {
            return false;
        }
        // The reference might be shared if it comes from an exported array. If the variable is
        // local to the file, then it likely isn't shared. Otherwise the reference likely comes
        // from an imported symbol like an array of shared common components.
        self.in_file.and_then(|identity| identity.is_exported).unwrap_or(true)
    }
}

/// `UnusedStandaloneImportsRule.checkNode`. `category` is `unusedStandaloneImports` of the
/// configuration; `None` is `suppress`.
pub fn check_unused_standalone_imports(
    file: &Arc<SourceText>,
    component: &StandaloneImports<'_>,
    category: Option<Category>,
) -> Vec<Diagnostic> {
    let Some(category) = category else { return Vec::new() };
    let unused: Vec<&StandaloneImport<'_>> = component
        .imports
        .iter()
        .filter(|import| import.is_unused && !import.is_potential_shared_reference())
        .collect();
    if unused.is_empty() {
        return Vec::new();
    }
    let diagnostic = |span: SourceRange, message: String| Diagnostic {
        location: Some(Location::new(file, span.start, span.end)),
        ..Diagnostic::global(ng_error_code(code::UNUSED_STANDALONE_IMPORTS), category, message)
    };
    if unused.len() == component.imports.len()
        && let Some(property) = component.property
    {
        return vec![diagnostic(property, "All imports are unused".to_string())];
    }
    unused
        .into_iter()
        .map(|import| {
            let span = import
                .in_list
                .or(import.in_file.map(|identity| identity.span))
                .unwrap_or(component.list);
            let message = format!(
                "{} is not used within the template of {}",
                import.name, component.component
            );
            diagnostic(span, message)
        })
        .collect()
}

/// `SourceFileValidator.getDiagnosticsForFile`, with what [`check_unused_imports`] found in the
/// classes of the file.
///
/// ngtsc runs all rules on a node before it goes on to the next one, so the unused imports of a
/// class come before what is in its members.
pub fn get_diagnostics_for_file(
    file: &Arc<SourceText>,
    unused_imports: Vec<UnusedImports>,
    angular_version: Option<AngularVersion>,
) -> Vec<Diagnostic> {
    let mut unused_imports = unused_imports.into_iter().peekable();
    let mut diagnostics = Vec::new();
    for diagnostic in check_initializer_apis(file, angular_version) {
        let start = diagnostic.location.as_ref().map_or(0, |location| location.start);
        while let Some(unused) = unused_imports.next_if(|unused| unused.list_start < start) {
            diagnostics.extend(unused.diagnostics);
        }
        diagnostics.push(diagnostic);
    }
    diagnostics.extend(unused_imports.flat_map(|unused| unused.diagnostics));
    diagnostics
}

/// `InitializerApiUsageRule` and `ForbiddenRequiredInitializersInvocationRule`.
fn check_initializer_apis(
    file: &Arc<SourceText>,
    angular_version: Option<AngularVersion>,
) -> Vec<Diagnostic> {
    let text = &*file.text;
    // A cheap test first: most files have none of it.
    let names = ["input", "model", "output", "viewChild", "contentChild", "* as"];
    if !text.contains("@angular/core") || !names.iter().any(|name| text.contains(name)) {
        return Vec::new();
    }
    let allocator = Allocator::default();
    let Some(program) = parse(file, &allocator) else { return Vec::new() };
    if !initializer_api_usage_needs_semantic(program) {
        return Vec::new();
    }
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let constants = collect_string_consts(&allocator, program);
    initializer_api_usage_errors_with_semantic(program, &constants, &semantic, angular_version)
        .into_iter()
        .filter_map(|error| {
            let code = error.code.number.as_deref()?.strip_prefix("NG")?.parse().ok()?;
            let label = error.labels.first()?;
            let (start, end) = (label.offset(), label.offset() + label.len());
            Some(Diagnostic {
                location: Some(Location::new(file, file.utf16(start), file.utf16(end))),
                ..Diagnostic::global(ng_error_code(code), Category::Error, error.message.as_ref())
            })
        })
        .collect()
}

/// `None` if the file nests so deep that the parser would overflow the stack.
fn parse<'a>(file: &'a SourceText, allocator: &'a Allocator) -> Option<&'a Program<'a>> {
    if !source_fits(&file.text) {
        return None;
    }
    let source_type = SourceType::from_path(&*file.name).unwrap_or_default();
    Some(allocator.alloc(Parser::new(allocator, &file.text, source_type).parse().program))
}

/// What [`check_unused_imports`] found in a class.
#[derive(Clone, Debug)]
pub struct UnusedImports {
    /// Where the list of `imports` starts.
    list_start: u32,
    diagnostics: Vec<Diagnostic>,
}

/// Collects what [`check_unused_standalone_imports`] needs of a component, and runs it.
pub(crate) fn check_unused_imports(
    registry: &Registry<'_>,
    class: ClassId,
    bound: &R3BoundTarget<'_, '_>,
    file: &Arc<SourceText>,
    category: Option<Category>,
) -> Option<UnusedImports> {
    category?;
    let directive = registry.own_directive(class).filter(|directive| directive.is_standalone)?;
    let raw_imports = directive.component.as_ref()?.imports.as_ref()?.place.0;
    let imports = &registry.directive_lists(class).imports.as_ref()?.references;
    let used_directives: FxHashSet<&str> =
        bound.get_used_directives().iter().map(|&id| bound.directive(id).ref_key).collect();
    let used_pipes = bound.get_used_pipes();
    let is_unused = |class: ClassId| {
        if let Some(directive) = registry.directive(class) {
            directive.own.is_standalone && !used_directives.contains(registry.class_key(class))
        } else {
            registry.pipe(class).is_some_and(|pipe| {
                let name = pipe.name.as_ref();
                pipe.is_standalone && name.is_some_and(|name| !used_pipes.contains(&name.as_str()))
            })
        }
    };
    let unused: Vec<bool> = imports.iter().map(|import| is_unused(import.class)).collect();
    // Only then is the file read again.
    if !unused.contains(&true) {
        return None;
    }
    let allocator = Allocator::default();
    let program = parse(file, &allocator)?;
    let byte = |position| u32::try_from(file.byte(position)).unwrap_or(u32::MAX);
    let list = Span::new(byte(raw_imports.start), byte(raw_imports.end));
    let list = List { file, class, program, range: raw_imports, span: list };
    let imports = imports.iter().zip(unused).map(|(import, is_unused)| {
        let in_list = if is_unused { list.identity_in_expression(import) } else { None };
        StandaloneImport {
            name: registry.class(import.class).name.as_str(),
            is_unused,
            in_list,
            in_file: if is_unused && in_list.is_none() { list.identity_in(import) } else { None },
        }
    });
    let component = StandaloneImports {
        component: registry.class(class).name.as_str(),
        property: list.property(),
        list: raw_imports,
        imports: imports.collect(),
    };
    let diagnostics = check_unused_standalone_imports(file, &component, category);
    (!diagnostics.is_empty())
        .then_some(UnusedImports { list_start: raw_imports.start, diagnostics })
}

/// The list of `imports` of a component, in its file.
struct List<'c> {
    file: &'c SourceText,
    class: ClassId,
    program: &'c Program<'c>,
    range: SourceRange,
    span: Span,
}

impl List<'_> {
    /// `Reference.getIdentityInExpression`.
    fn identity_in_expression(&self, reference: &Reference<'_>) -> Option<SourceRange> {
        // The place is that of a constant if this has the class in a list. Without an identifier in
        // the list it is all of the list, or a property access.
        let (file, place) = reference.place?;
        let is_in_list = file == self.class.file
            && self.range.start <= place.start
            && place.end <= self.range.end;
        let is_identifier = || is_valid_identifier(self.file.slice(place.start, place.end));
        (is_in_list && is_identifier()).then_some(place)
    }

    /// `Reference.getIdentityIn` of the file.
    fn identity_in(&self, reference: &Reference<'_>) -> Option<Identity> {
        // The first identifier is the name of the class, which is in no variable statement.
        if reference.class.file == self.class.file {
            let span = reference.place.map_or(self.range, |(_, place)| place);
            return Some(Identity { span, is_exported: None });
        }
        let mut identifiers = reference.identifiers.iter();
        let (_, name) = identifiers.find(|(file, _)| *file == self.class.file)?;
        // It is in the value of a constant that the list leads to.
        let mut names = Names { within: Some(self.span), ..Names::default() };
        names.visit_program(self.program);
        let mut seen: FxHashSet<&str> = names.found.iter().map(|(name, _)| *name).collect();
        let mut pending: Vec<&str> = names.found.into_iter().map(|(name, _)| name).collect();
        while let Some(constant) = pending.pop() {
            for (declaration, is_exported) in variables(self.program) {
                for variable in &declaration.declarations {
                    let is_it = variable
                        .id
                        .get_binding_identifier()
                        .is_some_and(|identifier| identifier.name == constant);
                    let Some(value) = variable.init.as_ref().filter(|_| is_it) else { continue };
                    let mut names = Names::default();
                    names.visit_expression(value);
                    if let Some((_, span)) = names.found.iter().find(|(found, _)| found == name) {
                        return Some(Identity {
                            span: SourceRange {
                                start: self.file.utf16(span.start),
                                end: self.file.utf16(span.end),
                            },
                            is_exported: Some(is_exported),
                        });
                    }
                    pending.extend(
                        names.found.into_iter().map(|(name, _)| name).filter(|it| seen.insert(it)),
                    );
                }
            }
        }
        None
    }

    /// The name of the property assignment around the list.
    fn property(&self) -> Option<SourceRange> {
        let mut property = Property { list: self.span, name: None };
        property.visit_program(self.program);
        property.name.map(|name| SourceRange {
            start: self.file.utf16(name.start),
            end: self.file.utf16(name.end),
        })
    }
}

/// The variable statements at the top of a file, and whether each is exported.
fn variables<'c>(
    program: &'c Program<'c>,
) -> impl Iterator<Item = (&'c VariableDeclaration<'c>, bool)> {
    program.body.iter().filter_map(|statement| match statement {
        Statement::VariableDeclaration(declaration) => Some((&**declaration, false)),
        Statement::ExportDeclaration(export) => match &export.declaration {
            Declaration::VariableDeclaration(declaration) => Some((&**declaration, true)),
            _ => None,
        },
        _ => None,
    })
}

/// Finds names that are used, in a span or everywhere.
#[derive(Default)]
struct Names<'a> {
    within: Option<Span>,
    found: Vec<(&'a str, Span)>,
}

impl<'a> Visit<'a> for Names<'a> {
    fn visit_expression(&mut self, expression: &Expression<'a>) {
        let span = expression.span();
        if self.within.is_none_or(|within| within.start < span.end && span.start < within.end) {
            walk::walk_expression(self, expression);
        }
    }

    fn visit_identifier_reference(&mut self, identifier: &IdentifierReference<'a>) {
        if self.within.is_none_or(|within| within.contains_inclusive(identifier.span)) {
            self.found.push((identifier.name.as_str(), identifier.span));
        }
    }
}

/// Finds the innermost property assignment around an expression.
struct Property {
    list: Span,
    name: Option<Span>,
}

impl<'a> Visit<'a> for Property {
    fn visit_object_property(&mut self, property: &ObjectProperty<'a>) {
        if !property.value.span().contains_inclusive(self.list) {
            return;
        }
        if !property.shorthand {
            self.name = Some(property.key.span());
        }
        walk::walk_object_property(self, property);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use oxc_angular_binder::offsets::SourceRange;

    use super::{Identity, StandaloneImport, StandaloneImports, check_unused_standalone_imports};
    use crate::diagnostic::{Category, Diagnostic};
    use crate::source_text::SourceText;

    fn check(imports: Vec<StandaloneImport<'_>>) -> Vec<(u32, String)> {
        let file = Arc::new(SourceText::new("/test.ts", " ".repeat(99)));
        let component = StandaloneImports {
            component: "MyComp",
            property: Some(SourceRange { start: 10, end: 17 }),
            list: SourceRange { start: 19, end: 40 },
            imports,
        };
        let place =
            |diagnostic: Diagnostic| (diagnostic.location.unwrap().start, diagnostic.message.text);
        check_unused_standalone_imports(&file, &component, Some(Category::Warning))
            .into_iter()
            .map(place)
            .collect()
    }

    fn import(name: &str, is_unused: bool, in_list: Option<u32>) -> StandaloneImport<'_> {
        let in_list = in_list.map(|start| SourceRange { start, end: start + 1 });
        StandaloneImport { name, is_unused, in_list, in_file: None }
    }

    fn in_constant(is_exported: Option<bool>) -> StandaloneImport<'static> {
        let in_file = Some(Identity { span: SourceRange { start: 2, end: 3 }, is_exported });
        StandaloneImport { in_file, ..import("UnusedDir", true, None) }
    }

    // The cases of `unused standalone imports` in upstream's `template_typecheck_spec.ts`.
    #[test]
    fn reports_unused_imports() {
        let used = || import("UsedDir", false, Some(20));
        let unused = import("UnusedDir", true, Some(29));
        let message = |name| format!("{name} is not used within the template of MyComp");
        assert_eq!(check(vec![used(), unused.clone()]), [(29, message("UnusedDir"))]);
        assert_eq!(check(vec![unused]), [(10, "All imports are unused".to_string())]);
        assert_eq!(check(vec![used()]), []);
        assert_eq!(check(Vec::new()), []);
        // In a constant of the file.
        assert_eq!(check(vec![used(), in_constant(Some(false))]), [(2, message("UnusedDir"))]);
        // In an exported constant, or in one of another file.
        assert_eq!(check(vec![used(), in_constant(Some(true))]), []);
        assert_eq!(check(vec![used(), in_constant(None)]), []);
        assert_eq!(check(vec![used(), import("UnusedDir", true, None)]), []);
    }
}
