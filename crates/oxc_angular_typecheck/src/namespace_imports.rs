//! `import * as f` of a module with `export =`, as TypeScript 5 and 6 see it.
//!
//! Without `esModuleInterop`, `f` is what the module exports, and can be called if that can. With it,
//! and always in TypeScript 7, `f` is an object with the same properties, which cannot be called: the
//! call is an error and has the type `any`. If the module exports a function, a class or a type
//! with no namespace, the import is an error of its own up to TypeScript 6 (TS2497), and `f` is what
//! the module exports as well.
//!
//! TypeScript 7 has no option for any of that. But it makes that object only if the module's name is
//! in an `ImportDeclaration`, and not if it is in a `JSImportDeclaration`, which the parser makes of the
//! `@import` of JavaScript. So the names of the modules for which there should be none get one of
//! these for a parent. The declaration itself stays as it is. All that is asked of a module's name
//! treats the two alike.

use tsrs_ast::{
    Diagnostic, INTERNAL_SYMBOL_NAME_DEFAULT, INTERNAL_SYMBOL_NAME_EXPORT_EQUALS, Kind, Node,
    NodeFactory, SourceFile, Symbol, SymbolFlags, get_namespace_declaration_node,
    is_export_declaration, is_import_declaration, is_js_import_declaration, is_named_exports,
    is_named_imports, is_source_file, is_string_literal_like, new_diagnostic,
};
use tsrs_checker::Checker;
use tsrs_compiler::Program;
use tsrs_core::arena::enter_owner;
use tsrs_core::{CompilerOptions, ModuleKind, ModuleResolutionKind, P, Tristate};
use tsrs_diagnostics::{ALL_MESSAGES, Message};
use tsrs_scanner::get_error_range_for_node;

/// "This module can only be referenced with ECMAScript imports/exports by turning on the '{0}' flag
/// and referencing its default export."
const ONLY_REFERENCED_BY_DEFAULT: i32 = 2497;

/// What the options say about the imports of modules with `export =`.
#[derive(Clone, Copy, Debug)]
pub struct Interop {
    /// Whether the `f` of an `import * as f` is an object with the properties of what the module
    /// exports, as with `esModuleInterop`.
    pub has_namespace: bool,
    /// Whether there is a default export then, as with `allowSyntheticDefaultImports`.
    pub has_default: bool,
}

impl Interop {
    /// The options have the defaults of their version already.
    pub fn new(options: &CompilerOptions) -> Self {
        let has_namespace = !options.es_module_interop.is_false();
        let is_node = (ModuleKind::NODE16..=ModuleKind::NODE_NEXT).contains(&options.module);
        let has_default = has_namespace
            || options.module == ModuleKind::SYSTEM
            || match options.module_resolution {
                ModuleResolutionKind::BUNDLER => true,
                ModuleResolutionKind::UNKNOWN => !is_node,
                _ => false,
            };
        let has_default = match options.allow_synthetic_default_imports {
            Tristate::Unknown => has_default,
            set => set.is_true(),
        };
        Self { has_namespace, has_default }
    }
}

/// Decides for each `import * as f` of a program what `f` is. No checker of the program may run, and
/// none may have.
pub fn link(program: &'static Program, interop: Interop) {
    let mut is_bound = false;
    for &file in program.get_source_files() {
        for &specifier in file.imports.get() {
            let Some(parent) = specifier.parent() else { continue };
            let (declaration, is_linked) = if is_import_declaration(parent) {
                (parent, false)
            } else if is_js_import_declaration(parent)
                // Not one of the parser.
                && let Some(clause) = parent.import_clause()
                && let Some(declaration) = clause.parent().filter(|it| is_import_declaration(*it))
            {
                (declaration, true)
            } else {
                continue;
            };
            if get_namespace_declaration_node(declaration).is_none() {
                continue;
            }
            if !std::mem::replace(&mut is_bound, true) {
                program.bind_source_files();
            }
            let is_same = is_export_itself(program, file, specifier, interop);
            if is_same == is_linked {
                continue;
            }
            let parent = if is_same { twin(file, declaration) } else { declaration };
            specifier.set_parent(Some(parent));
        }
    }
}

/// A `JSImportDeclaration` with what is in an `ImportDeclaration`. It is freed with the file.
fn twin(file: P<SourceFile>, declaration: P<Node>) -> P<Node> {
    let _scope = enter_owner(file.addr());
    let import = declaration.as_import_declaration();
    let twin = NodeFactory::default().new_js_import_declaration(
        import.modifiers(),
        import.import_clause(),
        import.module_specifier(),
        import.attributes(),
    );
    twin.set_loc(declaration.loc());
    twin.set_flags(declaration.flags());
    twin.set_parent(declaration.parent());
    twin
}

/// Whether the `f` of an `import * as f` is what the module exports, and not an object with the
/// properties of that (`resolveESModuleSymbol`).
fn is_export_itself(
    program: &Program,
    file: P<SourceFile>,
    specifier: P<Node>,
    interop: Interop,
) -> bool {
    let module = program.get_resolved_module_from_module_specifier(file, specifier);
    let module = module.filter(|module| module.is_resolved());
    let target = module.and_then(|module| program.get_source_file(module.resolved_file_name));
    // An ambient module, or none.
    let Some(target) = target else { return !interop.has_namespace };
    if is_only_referenced_by_default(target) {
        return true;
    }
    if interop.has_namespace {
        return false;
    }
    let usage = program.get_emit_syntax_for_usage_location(file, specifier);
    let format = program.get_implied_node_format_for_emit(target);
    let kind = program.options().get_emit_module_kind();
    let is_node = (ModuleKind::NODE16..=ModuleKind::NODE_NEXT).contains(&kind);
    match usage {
        // An ES module of Node.js gets such an object for a CommonJS module, whatever the options say.
        ModuleKind::ES_NEXT => {
            format != ModuleKind::COMMON_JS && !(is_node && target.file_name().ends_with(".json"))
        }
        // It can be its `"module.exports"`.
        ModuleKind::COMMON_JS => !(is_node && format == ModuleKind::ES_NEXT),
        _ => true,
    }
}

/// Whether a module exports something with `export =` that is no variable and has no namespace, as far
/// as its file alone tells.
fn is_only_referenced_by_default(file: P<SourceFile>) -> bool {
    let exports = file.symbol().and_then(|module| module.exports());
    let Some(export) = exports.and_then(|it| it.lookup(INTERNAL_SYMBOL_NAME_EXPORT_EQUALS)) else {
        return false;
    };
    if !export.flags().intersects(SymbolFlags::Alias) {
        return is_no_namespace(export);
    }
    let declaration = export.declarations().first();
    let name = declaration
        .filter(|declaration| declaration.kind() == Kind::ExportAssignment)
        .and_then(|declaration| declaration.expression())
        .filter(|expression| expression.kind() == Kind::Identifier);
    let exported = name.and_then(|name| file.locals()?.lookup(name.text()));
    exported.is_some_and(|it| !it.flags().intersects(SymbolFlags::Alias) && is_no_namespace(it))
}

/// What a JSON file exports is the file itself, and a value that JavaScript assigns to
/// `module.exports` is a module.
fn is_no_namespace(export: P<Symbol>) -> bool {
    let is_module = |declaration: &P<Node>| {
        is_source_file(*declaration) || declaration.kind() == Kind::BinaryExpression
    };
    !export.flags().intersects(SymbolFlags::Module | SymbolFlags::Variable)
        && !export.declarations().iter().any(is_module)
}

/// The errors of a file that TypeScript 5 and 6 report for modules that can only be imported by
/// default.
pub fn errors(
    program: &Program,
    checker: &mut Checker,
    file: P<SourceFile>,
    interop: Interop,
) -> Vec<P<Diagnostic>> {
    let specifiers = file.imports.get().iter().copied();
    let specifiers = specifiers.filter(|specifier| is_string_literal_like(*specifier));
    let mut found = Vec::new();
    for specifier in specifiers {
        if !resolves_module(specifier, interop.has_default) {
            continue;
        }
        let Some(module) = checker.resolve_external_module_name_exported(specifier, None) else {
            continue;
        };
        let exports = module.exports();
        let Some(export) = exports.and_then(|it| it.lookup(INTERNAL_SYMBOL_NAME_EXPORT_EQUALS))
        else {
            continue;
        };
        if !is_no_namespace(checker.skip_alias(export)) {
            continue;
        }
        let option = if program.options().get_emit_module_kind() >= ModuleKind::ES2015 {
            "allowSyntheticDefaultImports"
        } else {
            "esModuleInterop"
        };
        if let Some(message) = message(ONLY_REFERENCED_BY_DEFAULT) {
            let range = get_error_range_for_node(file, specifier);
            found.push(new_diagnostic(Some(file), range, message, &[&option]));
        }
    }
    found
}

/// Whether more of a module is imported or exported than its default.
fn resolves_module(specifier: P<Node>, has_default: bool) -> bool {
    let Some(parent) = specifier.parent() else { return false };
    let bindings = if is_import_declaration(parent) || is_js_import_declaration(parent) {
        parent.import_clause().and_then(|clause| clause.as_import_clause().named_bindings)
    } else if is_export_declaration(parent) {
        parent.as_export_declaration().export_clause
    } else {
        None
    };
    bindings.is_some_and(|bindings| {
        if !is_named_imports(bindings) && !is_named_exports(bindings) {
            // `export * as f` has another error.
            return bindings.kind() == Kind::NamespaceImport;
        }
        bindings.elements().iter().any(|element| {
            let name = element.property_name().or_else(|| element.name());
            let is_default = name.is_some_and(|it| it.text() == INTERNAL_SYMBOL_NAME_DEFAULT);
            !(is_default && has_default)
        })
    })
}

fn message(code: i32) -> Option<&'static Message> {
    ALL_MESSAGES.into_iter().find(|message| message.code() == code)
}
