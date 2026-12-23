//! ngtsc's source-file validation rules (`ngtsc/validation/`).
//!
//! Unlike the per-class checks in [`crate::directive`], these run on every
//! call expression and class declaration in the file, wherever it appears.

use oxc_ast::ast::{
    CallExpression, Class, ClassElement, ClassType, Expression, IdentifierReference,
    ImportDeclarationSpecifier, Program, Statement,
};
use oxc_ast::ast_kind::AstKind;
use oxc_ast_visit::{Visit, walk};
use oxc_diagnostics::OxcDiagnostic;
use oxc_semantic::{AstNode, Semantic};
use oxc_span::GetSpan;
use oxc_syntax::scope::ScopeFlags;

use crate::AngularVersion;
use crate::diagnostics::{ErrorCode, ng_error};
use crate::directive::{
    INPUT_API, InitializerApi, MODEL_API, OUTPUT_API, OUTPUT_FROM_OBSERVABLE_API, QUERY_APIS,
    StringConsts, decorator_written_name, initializer_api, initializer_api_call,
};

/// The APIs ngtsc's `InitializerApiUsageRule` checks (`APIS_TO_CHECK`).
const APIS: [InitializerApi; 8] = [
    INPUT_API,
    MODEL_API,
    OUTPUT_API,
    OUTPUT_FROM_OBSERVABLE_API,
    QUERY_APIS[0],
    QUERY_APIS[1],
    QUERY_APIS[2],
    QUERY_APIS[3],
];

/// ngtsc's `shouldCheck`: the file imports one of the initializer functions
/// by name (under any alias) from its module, or the module as a namespace.
fn should_check(program: &Program<'_>) -> bool {
    program.body.iter().any(|stmt| {
        let Statement::ImportDeclaration(import) = stmt else { return false };
        let Some(module) = import.source.value.as_str() else { return false };
        if module != "@angular/core" && module != "@angular/core/rxjs-interop" {
            return false;
        }
        import.specifiers.as_ref().is_some_and(|specifiers| {
            specifiers.iter().any(|specifier| match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                    APIS.iter().any(|&(name, owning_module)| {
                        specifier.imported.name().as_str() == name && module == owning_module
                    })
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => true,
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => false,
            })
        })
    })
}

/// The module that imports `id`'s declaration — the `ImportDeclaration`
/// containing it, like upstream's `getContainingImportDeclaration`.
fn importing_module<'a>(declaration: &AstNode<'a>, semantic: &Semantic<'a>) -> Option<&'a str> {
    let AstKind::ImportDeclaration(import) = semantic.nodes().parent_kind(declaration.id()) else {
        return None;
    };
    import.source.value.as_str()
}

/// The declaration `id`'s reference resolves to when it's the symbol's only
/// declaration: ngtsc's `symbol.declarations.length === 1` —
/// `getSymbolAtLocation` on a shadowed identifier lands on the parameter or
/// local, not the import.
fn sole_declaration<'s, 'a>(
    id: &IdentifierReference<'a>,
    semantic: &'s Semantic<'a>,
) -> Option<&'s AstNode<'a>> {
    let reference_id = id.reference_id.get()?;
    let symbol_id = semantic.scoping().get_reference(reference_id).symbol_id()?;
    (semantic.scoping().symbol_declarations(symbol_id).count() == 1)
        .then(|| semantic.symbol_declaration(symbol_id))
}

/// ngtsc's `getDirectImportOfIdentifier`: the `(module, exported name)` `id`
/// imports, when its symbol's only declaration is an import specifier —
/// `import {f}` gives the imported name, `import f` and `import * as f`
/// fall back to the local one (`getExportedName`). Anything else resolves
/// to `None`.
fn direct_import_of<'a>(
    id: &IdentifierReference<'a>,
    semantic: &Semantic<'a>,
) -> Option<(&'a str, &'a str)> {
    let declaration = sole_declaration(id, semantic)?;
    let name = match declaration.kind() {
        AstKind::ImportSpecifier(specifier) => specifier.imported.name().as_str(),
        AstKind::ImportDefaultSpecifier(_) | AstKind::ImportNamespaceSpecifier(_) => {
            id.name.as_str()
        }
        _ => return None,
    };
    Some((importing_module(declaration, semantic)?, name))
}

/// ngtsc's `getImportOfNamespacedIdentifier`: the module `id`'s symbol is a
/// namespace import of — `ns` in `ns.f`, where the caller checks `f`.
fn namespace_import_of<'a>(
    id: &IdentifierReference<'a>,
    semantic: &Semantic<'a>,
) -> Option<&'a str> {
    let declaration = sole_declaration(id, semantic)?;
    if !matches!(declaration.kind(), AstKind::ImportNamespaceSpecifier(_)) {
        return None;
    }
    importing_module(declaration, semantic)
}

/// ngtsc's last `tryParseInitializerApi` step, `reflector.getImportOfIdentifier`
/// on the API's identifier — "using the type checker ... accounts for things
/// like shadowed variables": `f` (or `f` in `f.required`) only when `id`
/// resolves to an import of `api`'s name from its module; `ns.f` (or `ns.f`
/// in `ns.f.required`) only when `ns` resolves to a namespace import of the
/// module. Any other binding — a parameter, a local, an unrelated import —
/// means the call isn't one of the API's.
fn is_api_reference<'a>(
    callee: &Expression<'a>,
    api: InitializerApi,
    semantic: &Semantic<'a>,
) -> bool {
    // `f` — its binding must be the import.
    let named = |expr: &Expression<'a>| {
        let Expression::Identifier(id) = expr else { return false };
        direct_import_of(id, semantic)
            .is_some_and(|(module, name)| module == api.1 && name == api.0)
    };
    // `ns.f` — `ns` must be a namespace import of the module.
    let namespaced = |expr: &Expression<'a>| {
        let Expression::StaticMemberExpression(member) = expr else { return false };
        let Expression::Identifier(ns) = &member.object else { return false };
        member.property.name == api.0 && namespace_import_of(ns, semantic) == Some(api.1)
    };
    named(callee)
        || namespaced(callee)
        || match callee {
            // `f.required` / `ns.f.required` — the API reference is the object.
            Expression::StaticMemberExpression(member) if member.property.name == "required" => {
                named(&member.object) || namespaced(&member.object)
            }
            _ => false,
        }
}

/// `InitializerApiUsageRule::checkNode` over every call expression.
struct InitializerApiUsage<'c, 'a> {
    consts: &'c StringConsts<'a>,
    /// The semantic model, for resolving callee identifiers to their binding
    /// like `getSymbolAtLocation` does upstream.
    semantic: &'c Semantic<'a>,
    /// The `AstKind`s enclosing the node being entered, innermost last.
    ancestors: std::vec::Vec<AstKind<'a>>,
    /// The file's text, when required initializers are checked too.
    source: Option<&'a str>,
    diagnostics: std::vec::Vec<OxcDiagnostic>,
}

impl<'a> InitializerApiUsage<'_, 'a> {
    fn check_call(&mut self, call: &'a CallExpression<'a>) {
        // The direct parent of the call. If it wraps the call in parentheses
        // or an `as` cast, upstream's `node` stops being a call expression
        // and the rule reports nothing — `x = (input(0))` and
        // `x = input(0) as any` never error. `!`/`satisfies` don't count.
        // TypeScript has no node around an optional chain (`x = input?.(0)`).
        let mut parents = self.ancestors.iter().rev();
        let Some(parent) = parents.find(|kind| !matches!(kind, AstKind::ChainExpression(_))) else {
            return;
        };
        if matches!(parent, AstKind::ParenthesizedExpression(_) | AstKind::TSAsExpression(_)) {
            return;
        }
        let Some((api, is_required)) = initializer_api(&call.callee, Some(self.consts), &APIS)
        else {
            return;
        };
        // The file-level import map is only the cheap pre-filter upstream's
        // `ImportedSymbolsTracker` plays; a shadowed name still passes it.
        if !is_api_reference(&call.callee, api, self.semantic) {
            return;
        }
        let function_name = format!("{}{}", api.0, if is_required { ".required" } else { "" });

        // The initializer of a class property (or auto-accessor) is the one
        // supported position, and only on a `@Component` / `@Directive` class
        // declaration. `closestClass` climbs past class expressions upstream,
        // to the nearest declaration.
        let prop = match parent {
            AstKind::PropertyDefinition(prop) => prop.value.as_ref(),
            AstKind::AccessorProperty(accessor) => accessor.value.as_ref(),
            _ => None,
        };
        if let Some(prop) = prop
            && prop.span() == call.span
        {
            let class = self.ancestors.iter().rev().find_map(|kind| match kind {
                AstKind::Class(class) if class.r#type == ClassType::ClassDeclaration => {
                    Some(*class)
                }
                _ => None,
            });
            if let Some(class) = class {
                // Upstream checks `decorator.import?.from === '@angular/core'`,
                // resolved through the type checker — a shadowed `Directive`
                // param doesn't count. Resolve through the semantic model like
                // `is_api_reference` does for the call.
                let is_component_or_directive = class.decorators.iter().any(|d| {
                    if !matches!(decorator_written_name(d), "Component" | "Directive") {
                        return false;
                    }
                    let callee = match &d.expression {
                        Expression::CallExpression(call) => &call.callee,
                        expr => expr,
                    };
                    match callee {
                        Expression::Identifier(id) => direct_import_of(id, self.semantic)
                            .is_some_and(|(module, _)| module == crate::r3::CORE),
                        Expression::StaticMemberExpression(member) => {
                            matches!(&member.object, Expression::Identifier(ns) if
                                namespace_import_of(ns, self.semantic) == Some(crate::r3::CORE))
                        }
                        _ => false,
                    }
                });
                if !is_component_or_directive {
                    self.diagnostics.push(
                        ng_error(
                            ErrorCode::UnsupportedInitializerApiUsage,
                            format!(
                                "Unsupported call to the {function_name} function. \
                             This function can only be used as the initializer \
                             of a property on a @Component or @Directive class."
                            ),
                        )
                        .with_label(call.span),
                    );
                }
                return;
            }
        }
        self.diagnostics.push(
            ng_error(
                ErrorCode::UnsupportedInitializerApiUsage,
                format!(
                    "Unsupported call to the {function_name} function. \
                 This function can only be called in the initializer of a class member."
                ),
            )
            .with_label(call.span),
        );
    }
}

/// The APIs with a `required` function, which ngtsc's
/// `ForbiddenRequiredInitializersInvocationRule` checks.
const REQUIRED_APIS: [InitializerApi; 6] =
    [INPUT_API, MODEL_API, QUERY_APIS[0], QUERY_APIS[1], QUERY_APIS[2], QUERY_APIS[3]];

impl<'a> InitializerApiUsage<'_, 'a> {
    /// `ForbiddenRequiredInitializersInvocationRule::checkNode`.
    fn check_required_initializers(&mut self, class: &'a Class<'a>) {
        let Some(source) = self.source else { return };
        let properties = || {
            class.body.body.iter().filter_map(|element| match element {
                ClassElement::PropertyDefinition(p) => Some((&p.key, p.value.as_ref()?)),
                ClassElement::AccessorProperty(p) => Some((&p.key, p.value.as_ref()?)),
                _ => None,
            })
        };
        let required: std::vec::Vec<_> = properties()
            .filter_map(|(key, value)| {
                let (api, is_required, call) =
                    initializer_api_call(value, Some(self.consts), &REQUIRED_APIS)?;
                if !is_required || !is_api_reference(&call.callee, api, self.semantic) {
                    return None;
                }
                // `initializer.expression.expression.getText()`: `input` for
                // `input.required()`.
                let function = inner_expression(inner_expression(value)).span();
                Some((key.span().source_text(source), function.source_text(source)))
            })
            .collect();
        if required.is_empty() {
            return;
        }
        let mut invocations =
            RequiredInvocations { required, source, diagnostics: &mut self.diagnostics };
        for (_, value) in properties() {
            invocations.visit_expression(value);
        }
        if let Some(constructor) = crate::util::find_constructor(class) {
            invocations.visit_function(&constructor.value, ScopeFlags::Constructor);
        }
    }
}

/// The `expression` of the TypeScript node for `expr`.
fn inner_expression<'b, 'a>(expr: &'b Expression<'a>) -> &'b Expression<'a> {
    match expr {
        Expression::ParenthesizedExpression(e) => &e.expression,
        Expression::TSAsExpression(e) => &e.expression,
        Expression::CallExpression(call) => &call.callee,
        Expression::StaticMemberExpression(member) => &member.object,
        expr => expr,
    }
}

/// Finds the calls `this.a()` for the `(name, function)` of each required
/// initializer. An arrow function or function expression may run later, so
/// what's in one is fine.
struct RequiredInvocations<'d, 'a> {
    required: std::vec::Vec<(&'a str, &'a str)>,
    source: &'a str,
    diagnostics: &'d mut std::vec::Vec<OxcDiagnostic>,
}

impl<'a> RequiredInvocations<'_, 'a> {
    fn check_callee(&mut self, callee: &Expression<'a>) {
        let (object, name, span) = match callee {
            Expression::StaticMemberExpression(member) => {
                (&member.object, member.property.span, member.span)
            }
            Expression::PrivateFieldExpression(member) => {
                (&member.object, member.field.span, member.span)
            }
            _ => return,
        };
        if !matches!(object, Expression::ThisExpression(_)) {
            return;
        }
        let name = name.source_text(self.source);
        if let Some((_, function)) = self.required.iter().find(|(required, _)| *required == name) {
            self.diagnostics.push(
                ng_error(
                    ErrorCode::ForbiddenRequiredInitializerInvocation,
                    format!(
                        "`{name}` is a required `{function}` and does not have a value in this \
                         context."
                    ),
                )
                .with_label(span),
            );
        }
    }
}

impl<'a> Visit<'a> for RequiredInvocations<'_, 'a> {
    fn visit_expression(&mut self, expr: &Expression<'a>) {
        if !matches!(
            expr,
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
        ) {
            walk::walk_expression(self, expr);
        }
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        self.check_callee(&call.callee);
        walk::walk_call_expression(self, call);
    }
}

impl<'a> Visit<'a> for InitializerApiUsage<'_, 'a> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::CallExpression(call) => self.check_call(call),
            AstKind::Class(class) if class.r#type == ClassType::ClassDeclaration => {
                self.check_required_initializers(class);
            }
            _ => {}
        }
        self.ancestors.push(kind);
    }

    fn leave_node(&mut self, _kind: AstKind<'a>) {
        self.ancestors.pop();
    }
}

/// Whether [`initializer_api_usage_errors_with_semantic`] reads the semantic
/// model at all, so a caller building one to share knows if it needs the
/// node store (`SemanticBuilder::with_build_nodes`).
pub fn initializer_api_usage_needs_semantic(program: &Program<'_>) -> bool {
    should_check(program)
}

/// ngtsc's `InitializerApiUsageRule` (UNSUPPORTED_INITIALIZER_API_USAGE): a
/// diagnostic for every call to an initializer API outside the initializer of
/// a property on a `@Component` / `@Directive` class. With an Angular version
/// that has it, also its `ForbiddenRequiredInitializersInvocationRule`
/// (FORBIDDEN_REQUIRED_INITIALIZER_INVOCATION).
///
/// `semantic` was built for `program`, so the `IdentifierReference`s resolve to
/// their bindings like upstream's `checker.getSymbolAtLocation`. When
/// [`initializer_api_usage_needs_semantic`] holds, it must have been built
/// `with_build_nodes(true)`.
pub fn initializer_api_usage_errors_with_semantic<'a>(
    program: &'a Program<'a>,
    consts: &StringConsts<'a>,
    semantic: &Semantic<'a>,
    angular_version: Option<AngularVersion>,
) -> std::vec::Vec<OxcDiagnostic> {
    if !should_check(program) {
        return std::vec::Vec::new();
    }
    debug_assert!(
        !semantic.nodes().is_empty(),
        "initializer API validation needs a semantic model built with nodes"
    );
    let mut rule = InitializerApiUsage {
        consts,
        semantic,
        ancestors: std::vec::Vec::new(),
        source: angular_version
            .is_none_or(|version| version.rejects_required_initializer_invocations())
            .then_some(program.source_text),
        diagnostics: std::vec::Vec::new(),
    };
    rule.visit_program(program);
    rule.diagnostics
}
