//! A suggestion for names that a template cannot read.
//!
//! Ports `getExposeSymbolSuggestion` of `ngtsc/typecheck/src/diagnostics.ts`. What
//! `ngtsc/util/src/module_scope.ts` finds in the statements of a file is in its symbols.

use tsrs_ast::{
    Diagnostic as TsDiagnostic, SourceFile, SymbolFlags, is_type_only_import_declaration,
};
use tsrs_checker::Checker;
use tsrs_core::P;

use crate::checker::is_access_on_this;

/// Whether a file is a default library with globals that are too generic to suggest: names like
/// `name`, `status`, `open` or `close` are DOM globals, but a template that uses them almost always
/// means a missing property of the component.
fn is_ignored_library(file_name: &str) -> bool {
    let name = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    let library = name.strip_prefix("lib.").filter(|name| name.ends_with(".d.ts"));
    library.is_some_and(|name| {
        ["dom", "webworker", "scripthost"].iter().any(|ignored| name.starts_with(ignored))
    })
}

/// Template and host binding expressions read bare names from the component instance (`foo` is
/// `this.foo`), so a symbol that is imported or declared in the component's file, or a global,
/// can't be used directly. When TypeScript reports that such a property doesn't exist, checks
/// whether the name refers to a value in the file or a global. If so, returns a sentence suggesting
/// to expose it as a member of the class, e.g. `protected readonly foo = foo;`.
pub(crate) fn expose_symbol_suggestion(
    diagnostic: &TsDiagnostic,
    component_file: P<SourceFile>,
    checker: &mut Checker,
) -> Option<String> {
    // Property 'X' does not exist on type 'Y'. Did you mean 'Z'?
    if !matches!(diagnostic.code(), 2339 | 2551) {
        return None;
    }
    let (text, start) = (diagnostic.file()?.text(), diagnostic.pos()?);
    if !is_access_on_this(text, start) {
        return None;
    }
    let name = text.get(start as usize..diagnostic.end()? as usize)?;
    let origin = symbol_origin(name, component_file, checker)?;
    Some(format!(
        "'{name}' is {origin}, but template expressions can only read members of the class. To use \
         it in the template, add it to the class, e.g. 'protected readonly {name} = {name};'."
    ))
}

/// Describes where `name` comes from if it's a value imported or declared in the component's file,
/// or a global (`findSymbolOrigin`).
fn symbol_origin(
    name: &str,
    component_file: P<SourceFile>,
    checker: &mut Checker,
) -> Option<&'static str> {
    // An exported value has a mark in the scope of the file.
    let value = SymbolFlags::Value | SymbolFlags::ExportValue;
    let local = component_file.locals().and_then(|locals| locals.lookup(name));
    if let Some(symbol) = local.filter(|it| it.flags().intersects(value | SymbolFlags::Alias)) {
        if symbol.flags().intersects(value) {
            return Some("declared in this file");
        }
        let import = symbol.declarations().first().copied()?;
        if is_type_only_import_declaration(import) {
            return None;
        }
        if import.kind() == tsrs_ast::Kind::ImportEqualsDeclaration {
            return Some("declared in this file");
        }
        // Unresolvable imports resolve to the `unknown` symbol, which has no declarations.
        let target = checker.get_aliased_symbol(symbol);
        let is_value =
            target.declarations().is_empty() || target.flags().intersects(SymbolFlags::Value);
        return is_value.then_some("imported in this file");
    }

    let global = checker.resolve_name_exported(
        name,
        None,
        SymbolFlags::Value,
        /* exclude_globals */ false,
    )?;
    let is_ignored = global.declarations().iter().all(|declaration| {
        tsrs_ast::get_source_file_of_node(*declaration)
            .is_some_and(|file| is_ignored_library(file.file_name()))
    });
    (!is_ignored).then_some("a global")
}

#[cfg(test)]
mod tests {
    use super::is_ignored_library;

    #[test]
    fn libraries_with_generic_names() {
        assert!(is_ignored_library("bundled:///libs/lib.dom.d.ts"));
        assert!(is_ignored_library("lib.dom.iterable.d.ts"));
        assert!(is_ignored_library("C:\\libs\\lib.webworker.importscripts.d.ts"));
        assert!(!is_ignored_library("bundled:///libs/lib.es5.d.ts"));
        assert!(!is_ignored_library("/src/dom.d.ts"));
        assert!(!is_ignored_library("/src/lib.dom.ts"));
    }
}
