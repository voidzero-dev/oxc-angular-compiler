//! The questions the extended template checks and the analyzer ask the type checker.

use tsrs_ast::{Kind, Node, SourceFile, Symbol, SymbolFlags};
use tsrs_checker::{Checker, SignatureKind, Type, TypeFlags};
use tsrs_core::P;

use crate::translate::read_span_comment;

/// `findFirstMatchingNode` with a span: the outermost node of `file` whose trailing comment names the template span.
pub fn node_with_span(file: P<SourceFile>, span: (u32, u32)) -> Option<P<Node>> {
    fn visit(node: P<Node>, file: P<SourceFile>, span: (u32, u32)) -> Option<P<Node>> {
        if read_span_comment(node, file) == Some(span) {
            return Some(node);
        }
        let mut found = None;
        node.for_each_child(&mut |child| {
            found = visit(child, file, span);
            found.is_some()
        });
        found
    }
    visit(file.as_node(), file, span)
}

/// What `getTypeOfSymbol` + the extended checks read of an expression's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypeFacts {
    /// `any` or `unknown`: the checks make no assumption about these.
    pub is_any_or_unknown: bool,
    /// `type.getNonNullableType() !== type` (NG8102, NG8107).
    pub is_nullable: bool,
    /// `isSignalReference` (NG8109).
    pub is_signal: bool,
    /// `type.getCallSignatures().length > 0` (NG8111, NG8115, NG8117).
    pub has_call_signatures: bool,
}

const SIGNAL_TYPES: [&str; 5] =
    ["WritableSignal", "Signal", "InputSignal", "InputSignalWithTransform", "ModelSignal"];

fn is_signal_symbol(symbol: P<Symbol>) -> bool {
    symbol.declarations().iter().any(|&declaration| {
        matches!(declaration.kind(), Kind::InterfaceDeclaration | Kind::TypeAliasDeclaration)
            && declaration.name().is_some_and(|name| SIGNAL_TYPES.contains(&name.text()))
            && tsrs_ast::get_source_file_of_node(declaration)
                .is_some_and(|file| file.file_name().contains("@angular/core"))
    })
}

pub fn type_facts(checker: &mut Checker, node: P<Node>) -> TypeFacts {
    let ty: P<Type> = checker.get_type_at_location(node);
    let symbols = [ty.symbol(), ty.alias().and_then(|alias| alias.symbol())];
    TypeFacts {
        is_any_or_unknown: ty.flags().intersects(TypeFlags::Any | TypeFlags::Unknown),
        is_nullable: checker.get_non_nullable_type(ty) != ty,
        is_signal: symbols.into_iter().flatten().any(is_signal_symbol),
        has_call_signatures: !checker
            .get_signatures_of_type_exported(ty, SignatureKind::Call)
            .is_empty(),
    }
}

/// The type as TypeScript prints it.
pub fn type_text(checker: &mut Checker, node: P<Node>) -> String {
    let ty = checker.get_type_at_location(node);
    checker.type_to_string_exported(ty)
}

/// Every property access of `file`, for the query measurements.
pub fn property_reads(file: P<SourceFile>) -> Vec<P<Node>> {
    fn visit(node: P<Node>, out: &mut Vec<P<Node>>) {
        if node.kind() == Kind::PropertyAccessExpression {
            out.push(node);
        }
        node.for_each_child(&mut |child| {
            visit(child, out);
            false
        });
    }
    let mut out = Vec::new();
    visit(file.as_node(), &mut out);
    out
}

/// Where the declaration behind an identifier is, following imports and re-exports into `.d.ts` files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclarationSite {
    pub kind: Kind,
    pub name: String,
    pub file_name: String,
    pub start: u32,
}

/// `TypeScriptReflectionHost.getDeclarationOfIdentifier`.
pub fn declaration_of(checker: &mut Checker, identifier: P<Node>) -> Option<DeclarationSite> {
    let mut symbol = checker.get_symbol_at_location_exported(identifier)?;
    if symbol.flags.get().intersects(SymbolFlags::Alias) {
        symbol = checker.get_aliased_symbol(symbol);
    }
    let declaration = symbol.value_declaration().or(symbol.declarations().first().copied())?;
    let file = tsrs_ast::get_source_file_of_node(declaration)?;
    Some(DeclarationSite {
        kind: declaration.kind(),
        name: symbol.name().to_string(),
        file_name: file.file_name().to_string(),
        start: declaration.pos().source_offset()?,
    })
}

/// Every identifier in the `imports: [...]` array of a decorator, for the reflection measurements.
pub fn decorator_import_identifiers(file: P<SourceFile>) -> Vec<P<Node>> {
    fn visit(node: P<Node>, out: &mut Vec<P<Node>>) {
        if node.kind() == Kind::PropertyAssignment
            && node
                .name()
                .is_some_and(|name| name.kind() == Kind::Identifier && name.text() == "imports")
            && let Some(value) = node.initializer()
            && value.kind() == Kind::ArrayLiteralExpression
        {
            out.extend(value.elements().iter().filter(|e| e.kind() == Kind::Identifier));
        }
        node.for_each_child(&mut |child| {
            visit(child, out);
            false
        });
    }
    let mut out = Vec::new();
    visit(file.as_node(), &mut out);
    out
}
