//! What other files can see of a file.
//!
//! The counterpart of the signature of a file in TypeScript's `BuilderState`, which is the text of its
//! declaration file. That needs the type checker, and leaves out what still matters here: the type of
//! a private member decides whether two classes are the same, and a template can use it. So this is
//! the text itself without what no other file can notice.
//!
//! Left out are
//!
//! - white space and comments, but for documentation that says `@deprecated`;
//! - decorators: they have no effect on types, and `oxc_angular_project` compares what they say;
//! - the initial value of a variable or property that has a type;
//! - the body of a function with a return type, or without a `return` that has a value;
//! - the body of a constructor and of a `static` block, unless it can decide the type of a property
//!   without a type and value;
//! - the body of a setter.
//!
//! Everything else stays, such as the body of a function whose type is inferred. If in doubt, a
//! part stays: then too many files are checked again, and not too few.

use rustc_hash::FxHashSet;
use tsrs_ast::functionflags::{FunctionFlags, get_function_flags};
use tsrs_ast::{
    Kind, Node, SourceFile, for_each_return_statement, is_assignment_operator, is_class_like,
    is_external_or_common_js_module, is_json_source_file,
};
use tsrs_core::{P, ScriptKind};
use tsrs_scanner::skip_trivia;

/// Whether other files see the same in two versions of a file.
pub fn is_same_shape(old: P<SourceFile>, new: P<SourceFile>) -> bool {
    old.text() == new.text()
        || old.is_declaration_file() == new.is_declaration_file()
            // An `import.meta` anywhere makes a module of a file.
            && is_external_or_common_js_module(old) == is_external_or_common_js_module(new)
            && visible_text(old).zip(visible_text(new)).is_some_and(|(old, new)| old == new)
}

/// The text without what no other file can notice. `None` if that is not known: then any change
/// matters.
fn visible_text(file: P<SourceFile>) -> Option<String> {
    let is_typescript = matches!(file.script_kind(), ScriptKind::TS | ScriptKind::TSX);
    // Where something is wrong, a character can be in no node. JavaScript finds types in comments
    // and in the bodies of functions.
    if !is_typescript || is_json_source_file(file) || !file.diagnostics().is_empty() {
        return None;
    }
    let text = file.text();
    let mut parts = Parts { text, ..Parts::default() };
    parts.visit_children(file.as_node())?;
    if !parts.assigned.is_disjoint(&parts.functions) {
        return None;
    }
    parts.places.sort_unstable_by_key(|part| part.start);
    let mut visible = String::with_capacity(text.len());
    let mut end = 0;
    for part in &parts.places {
        // The nodes of a file do not overlap.
        write_tokens(text.get(end..part.start)?, &mut visible);
        end = part.end;
        // Something is there. What it is does not matter.
        visible.push_str(if part.is_hidden { "\u{0}" } else { text.get(part.start..part.end)? });
    }
    write_tokens(text.get(end..)?, &mut visible);
    Some(visible)
}

/// Copies names, numbers and punctuation, with a mark for white space: a line break can end
/// a statement.
fn write_tokens(text: &str, to: &mut String) {
    let mut rest = text;
    let mut gap = None;
    while let Some(next) = rest.chars().next() {
        if next.is_whitespace() || next == '\u{feff}' {
            let is_break = matches!(next, '\n' | '\r' | '\u{2028}' | '\u{2029}');
            gap = gap.max(Some(if is_break { '\n' } else { '\t' }));
            rest = &rest[next.len_utf8()..];
            continue;
        }
        let length = if rest.starts_with("//") {
            rest.find(['\n', '\r', '\u{2028}', '\u{2029}']).unwrap_or(rest.len())
        } else if let Some(comment) = rest.strip_prefix("/*") {
            comment.find("*/").map_or(rest.len(), |at| at + 4)
        } else {
            to.extend(gap.take());
            to.push(next);
            rest = &rest[next.len_utf8()..];
            continue;
        };
        let comment = &rest[..length];
        // Whoever uses it can be told so.
        if comment.starts_with("/**") && comment.contains("@deprecated") {
            to.push_str(comment);
        }
        let has_break = comment.contains(['\n', '\r', '\u{2028}', '\u{2029}']);
        gap = gap.max(Some(if has_break { '\n' } else { '\t' }));
        rest = &rest[length..];
    }
    to.extend(gap);
}

/// A part of the text, in bytes, that is not made of names and punctuation.
struct Part {
    start: usize,
    end: usize,
    is_hidden: bool,
}

#[derive(Default)]
struct Parts {
    text: &'static str,
    places: Vec<Part>,
    /// The functions and classes that properties can be added to by an assignment.
    functions: FxHashSet<&'static str>,
    /// The names that something hidden assigns to a property of.
    assigned: FxHashSet<&'static str>,
}

impl Parts {
    fn add(&mut self, node: P<Node>, is_hidden: bool) -> Option<()> {
        let start = skip_trivia(self.text, node.pos().source_offset()?) as usize;
        let end = node.end().source_offset()? as usize;
        // A node that is not there, such as a missing name.
        if start < end {
            self.places.push(Part { start, end, is_hidden });
        }
        Some(())
    }

    fn hide(&mut self, node: P<Node>) -> Option<()> {
        self.find_assigned(node);
        self.add(node, true)
    }

    fn visit_children(&mut self, node: P<Node>) -> Option<()> {
        self.visit_children_but(node, None)
    }

    fn visit_children_but(&mut self, node: P<Node>, hidden: Option<P<Node>>) -> Option<()> {
        let mut result = Some(());
        node.for_each_child(&mut |child| {
            result = if Some(child) == hidden { self.hide(child) } else { self.visit(child) };
            result.is_none()
        });
        result
    }

    /// `None` if something is not understood.
    fn visit(&mut self, node: P<Node>) -> Option<()> {
        let hidden = match node.kind() {
            Kind::StringLiteral
            | Kind::NoSubstitutionTemplateLiteral
            | Kind::TemplateHead
            | Kind::TemplateMiddle
            | Kind::TemplateTail
            | Kind::RegularExpressionLiteral
            | Kind::JsxText
            | Kind::JsxTextAllWhiteSpaces => return self.add(node, false),
            Kind::Decorator => return self.hide(node),
            Kind::VariableDeclaration | Kind::PropertyDeclaration => {
                let value = node.initializer();
                if value.is_some_and(is_function_value) {
                    self.functions.extend(node.name().and_then(identifier));
                }
                value.filter(|_| node.type_node().is_some())
            }
            Kind::FunctionDeclaration | Kind::ClassDeclaration => {
                self.functions.extend(node.name().and_then(identifier));
                node.body().filter(|&body| !decides_type(node, body))
            }
            Kind::ClassStaticBlockDeclaration => {
                let body = node.as_class_static_block_declaration().body;
                Some(body).filter(|&body| !decides_type(node, body))
            }
            Kind::MethodDeclaration
            | Kind::GetAccessor
            | Kind::SetAccessor
            | Kind::Constructor
            | Kind::FunctionExpression
            | Kind::ArrowFunction => node.body().filter(|&body| !decides_type(node, body)),
            _ => None,
        };
        self.visit_children_but(node, hidden)
    }

    /// Finds what `f.x = 1` in a hidden part assigns to: that can add to the type of a function.
    fn find_assigned(&mut self, node: P<Node>) {
        if node.kind() == Kind::BinaryExpression {
            let assignment = node.as_binary_expression();
            if is_assignment_operator(assignment.operator_token.kind()) {
                let mut target = assignment.left;
                while let Some(owner) = owner_of_access(target) {
                    target = owner;
                }
                self.assigned.extend(identifier(target));
            }
        }
        node.for_each_child(&mut |child| {
            self.find_assigned(child);
            false
        });
    }
}

/// The name of a node that is one.
fn identifier(node: P<Node>) -> Option<&'static str> {
    (node.kind() == Kind::Identifier).then(|| node.text())
}

fn is_function_value(value: P<Node>) -> bool {
    matches!(
        tsrs_ast::skip_parentheses(value).kind(),
        Kind::FunctionExpression | Kind::ArrowFunction | Kind::ClassExpression
    )
}

/// `a` of `a.b`, `a[b]`, `(a)` and `a!`.
fn owner_of_access(node: P<Node>) -> Option<P<Node>> {
    matches!(
        node.kind(),
        Kind::PropertyAccessExpression
            | Kind::ElementAccessExpression
            | Kind::ParenthesizedExpression
            | Kind::NonNullExpression
    )
    .then(|| node.expression())
    .flatten()
}

fn has_this(node: P<Node>) -> bool {
    node.kind() == Kind::ThisKeyword || node.for_each_child(&mut has_this)
}

/// Whether the body of a function can decide the type of something outside of it.
fn decides_type(function: P<Node>, body: P<Node>) -> bool {
    let parent_is_class = function.parent().is_some_and(is_class_like);
    match function.kind() {
        // `getFlowTypeInConstructor` and `getFlowTypeInStaticBlocks`
        Kind::Constructor | Kind::ClassStaticBlockDeclaration => {
            function.parent().is_none_or(|class| {
                class.members().iter().any(|member| {
                    member.kind() == Kind::PropertyDeclaration
                        && member.type_node().is_none()
                        && member.initializer().is_none()
                })
            })
        }
        Kind::SetAccessor if parent_is_class => false,
        // Whether the type of an argument is inferred first or last depends on whether there is
        // a `this` in it (`hasContextSensitiveParameters`).
        _ if function.type_node().is_some() => {
            !(function.kind() == Kind::FunctionDeclaration || parent_is_class) && has_this(body)
        }
        // Without such a `return` it returns nothing (`void`). A function in an expression can be
        // one that never returns, which its body decides.
        Kind::FunctionDeclaration | Kind::MethodDeclaration
            if function.kind() == Kind::FunctionDeclaration || parent_is_class =>
        {
            get_function_flags(Some(function)).intersects(FunctionFlags::Generator)
                || for_each_return_statement(body, |it| it.expression().is_some())
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tsrs_ast::{SourceFile, SourceFileParseOptions};
    use tsrs_core::P;

    use super::is_same_shape;
    use crate::overlay::{Overlay, OverlayFs};

    fn parse(text: &str) -> P<SourceFile> {
        let options = SourceFileParseOptions {
            file_name: "/a.ts".into(),
            path: "/a.ts".into(),
            ..SourceFileParseOptions::default()
        };
        let overlay = Overlay::in_memory();
        overlay.set("/a.ts", text);
        let fs = Arc::new(OverlayFs(overlay));
        let host = tsrs_compiler::new_compiler_host("/", fs, "", None, None, None);
        host.get_source_file(options).expect("there is a file")
    }

    /// Whether other files see a change.
    fn is_seen(old: &str, new: &str) -> bool {
        let seen = !is_same_shape(parse(old), parse(new));
        assert_eq!(seen, !is_same_shape(parse(new), parse(old)), "{old} {new}");
        seen
    }

    #[test]
    fn what_other_files_do_not_see() {
        for (old, new) in [
            ("export const a = 1;", "// More\nexport const a = 1;"),
            (
                "export const a = 1;\nconst b = 'x';",
                "export const a = 1;\n\n\n/* b */const b = 'x';",
            ),
            ("function f(): number { return 1; }", "function f(): number { return 2; }"),
            ("function f() { g(); }", "function f() { return; }"),
            ("class A { f() { g(); } }", "class A { f() { const x = () => { return 1; }; } }"),
            ("class A { a = 1; constructor() { f(); } }", "class A { a = 1; constructor() {} }"),
            ("class A { set a(b) { f(); } }", "class A { set a(b) {} }"),
            ("class A { a: number = 1; }", "class A { a: number = 2 + 2; }"),
            ("@A(1) class B { @C() d = 1; }", "@A(`2`) class B { @C({ e: 1 }) d = 1; }"),
            ("const f = (): number => { return 1; };", "const f = (): number => { return 2; };"),
        ] {
            assert!(!is_seen(old, new), "{old} -> {new}");
        }
    }

    #[test]
    fn what_other_files_see() {
        for (old, new) in [
            ("export const a = 1;", "export const a = 2;"),
            ("f(function (): B { return c; });", "f(function (): B { return this.c; });"),
            ("function f(): any { }", "function f(): any { return import.meta; }"),
            ("export const a = '//';", "export const a = '/*';"),
            ("function f() { return 1; }", "function f() { return ''; }"),
            ("function f() { if (a) { return; } }", "function f() { if (a) { return 1; } }"),
            ("function* f() { yield 1; }", "function* f() { yield ''; }"),
            ("const f = () => { throw 1; };", "const f = () => { };"),
            ("const f = { g() { throw 1; } };", "const f = { g() { } };"),
            ("class A { a; constructor() { this.a = 1; } }", "class A { a; constructor() { } }"),
            ("class A { static a; static { this.a = 1; } }", "class A { static a; static { } }"),
            ("class A { a: number; }", "class A { a: number = 1; }"),
            ("class A { private a = 1; }", "class A { private a = ''; }"),
            ("class A { get a() { return 1; } }", "class A { get a() { return ''; } }"),
            ("function f(): void; function f() {}", "function f() {}"),
            ("const a = 1;", "/** @deprecated */ const a = 1;"),
            ("let a: B", "let a: C"),
            ("class A { a\nb }", "class A { a; b: 1 }"),
            ("declare\nmodule\n{ }", "declare module\n{ }"),
            (
                "function f() {} function g() { f.a = 1; }",
                "function f() {} function g() { f.a = ''; }",
            ),
            (
                "const f = () => {}; class A { g() { f['a'] = 1; } }",
                "const f = () => {}; class A { g() { f['a'] = ''; } }",
            ),
            // What it was is not known.
            ("const a = ;", "const a = ; //"),
        ] {
            assert!(is_seen(old, new), "{old} -> {new}");
        }
    }
}
