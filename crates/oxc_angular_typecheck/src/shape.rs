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
//! - the body of a setter;
//! - an import that only what is left out uses ([`Shown`]).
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

/// The parts of a file. `None` if it is not known what other files can notice.
fn parts_of(file: P<SourceFile>) -> Option<Parts> {
    // Where something is wrong, a character can be in no node. JavaScript finds types in comments
    // and in the bodies of functions, and JSX uses the import of `React` without its name.
    if file.script_kind() != ScriptKind::TS
        || is_json_source_file(file)
        || !file.diagnostics().is_empty()
    {
        return None;
    }
    let mut parts = Parts { text: file.text(), ..Parts::default() };
    parts.visit_children(file.as_node())?;
    parts.assigned.is_disjoint(&parts.functions).then_some(parts)
}

/// Through which imports other files can see more than the file itself.
///
/// The type of what a file exports is made of its visible parts. If there is no name in them that an
/// import declares, what it leads to is only seen by the file itself, such as a service that
/// the bodies of its functions use, or a component that is only named in a decorator.
pub struct Shown {
    names: FxHashSet<&'static str>,
    /// The texts of all strings, but for those of `imports`.
    strings: FxHashSet<&'static str>,
    imports: Vec<Import>,
}

/// An import declaration.
struct Import {
    specifier: &'static str,
    names: Vec<&'static str>,
    /// Where it is, in bytes.
    start: usize,
    end: usize,
}

impl Import {
    fn is_used(&self, names: &FxHashSet<&'static str>) -> bool {
        self.names.iter().any(|name| names.contains(name))
    }
}

impl Shown {
    /// `None` if that is not known. Then everything is.
    pub fn of(file: P<SourceFile>) -> Option<Self> {
        let parts = parts_of(file)?;
        Some(Self { names: parts.names, strings: parts.strings, imports: parts.imports })
    }

    /// Whether others can see something that `specifier` leads to.
    pub fn has(&self, specifier: &str) -> bool {
        let mut imports =
            self.imports.iter().filter(|import| import.specifier == specifier).peekable();
        // `export … from`, `import('…')`, or an import that is not in the text.
        self.strings.contains(specifier)
            || imports.peek().is_none()
            || imports.any(|import| import.is_used(&self.names))
    }
}

/// The text without what no other file can notice. `None` if that is not known: then any change
/// matters.
fn visible_text(file: P<SourceFile>) -> Option<String> {
    let mut parts = parts_of(file)?;
    let text = parts.text;
    parts.places.sort_unstable_by_key(|part| part.start);
    let unused = parts.imports.iter().filter(|import| !import.is_used(&parts.names));
    let mut unused = unused.peekable();
    let mut visible = Visible::default();
    let mut end = 0;
    for part in &parts.places {
        // The nodes of a file do not overlap, but a string can be in an import.
        while let Some(import) = unused.next_if(|import| import.start <= part.start) {
            visible.write_tokens(text.get(end..import.start)?);
            visible.add_gap('\n');
            end = import.end;
        }
        if part.end <= end {
            continue;
        }
        visible.write_tokens(text.get(end..part.start)?);
        end = part.end;
        // Something is there. What it is does not matter.
        visible.write(if part.is_hidden { "\u{0}" } else { text.get(part.start..part.end)? });
    }
    visible.write_tokens(text.get(end..)?);
    Some(visible.text)
}

/// Names, numbers and punctuation, with a mark for white space: a line break can end a statement.
#[derive(Default)]
struct Visible {
    text: String,
    gap: Option<char>,
}

impl Visible {
    fn add_gap(&mut self, gap: char) {
        self.gap = self.gap.max(Some(gap));
    }

    fn write(&mut self, text: &str) {
        let gap = self.gap.take().filter(|_| !self.text.is_empty());
        self.text.extend(gap);
        self.text.push_str(text);
    }

    fn write_tokens(&mut self, text: &str) {
        let mut rest = text;
        while let Some(next) = rest.chars().next() {
            if next.is_whitespace() || next == '\u{feff}' {
                let is_break = matches!(next, '\n' | '\r' | '\u{2028}' | '\u{2029}');
                self.add_gap(if is_break { '\n' } else { '\t' });
                rest = &rest[next.len_utf8()..];
                continue;
            }
            let length = if rest.starts_with("//") {
                rest.find(['\n', '\r', '\u{2028}', '\u{2029}']).unwrap_or(rest.len())
            } else if let Some(comment) = rest.strip_prefix("/*") {
                comment.find("*/").map_or(rest.len(), |at| at + 4)
            } else {
                let next;
                (next, rest) = rest.split_at(next_length(rest));
                self.write(next);
                continue;
            };
            let comment = &rest[..length];
            // Whoever uses it can be told so.
            if comment.starts_with("/**") && comment.contains("@deprecated") {
                self.write(comment);
            }
            let has_break = comment.contains(['\n', '\r', '\u{2028}', '\u{2029}']);
            self.add_gap(if has_break { '\n' } else { '\t' });
            rest = &rest[length..];
        }
    }
}

/// The length of a part without white space and comments.
fn next_length(text: &str) -> usize {
    let ends =
        |character: char| character.is_whitespace() || character == '/' || character == '\u{feff}';
    let mut rest = text.char_indices().skip(1);
    rest.find(|&(_, it)| ends(it)).map_or(text.len(), |(at, _)| at)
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
    /// All names that are not hidden, but for those of `imports`.
    names: FxHashSet<&'static str>,
    /// See [`Shown`].
    strings: FxHashSet<&'static str>,
    imports: Vec<Import>,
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
            Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral => {
                self.strings.insert(node.text());
                return self.add(node, false);
            }
            Kind::Identifier => {
                self.names.insert(node.text());
                return Some(());
            }
            Kind::ImportDeclaration => return self.add_import(node),
            Kind::TemplateHead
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

    fn add_import(&mut self, node: P<Node>) -> Option<()> {
        let import = node.as_import_declaration();
        let mut names = Vec::new();
        if let Some(clause) = import.import_clause {
            names.extend(clause.name().and_then(identifier));
            let bindings = clause.as_import_clause().named_bindings;
            match bindings.map(|bindings| (bindings, bindings.kind())) {
                Some((bindings, Kind::NamespaceImport)) => {
                    names.extend(bindings.name().and_then(identifier));
                }
                Some((bindings, _)) => {
                    let elements = bindings.elements().iter();
                    names.extend(elements.filter_map(|element| identifier(element.name()?)));
                }
                None => {}
            }
        }
        self.imports.push(Import {
            specifier: import.module_specifier.text(),
            names,
            start: skip_trivia(self.text, node.pos().source_offset()?) as usize,
            end: node.end().source_offset()? as usize,
        });
        self.add_strings(node)
    }

    /// Adds the specifier, the attributes and names such as in `import { 'a-b' as c }`.
    fn add_strings(&mut self, node: P<Node>) -> Option<()> {
        let mut result = Some(());
        node.for_each_child(&mut |child| {
            result = if child.kind() == Kind::StringLiteral {
                self.add(child, false)
            } else {
                self.add_strings(child)
            };
            result.is_none()
        });
        result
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

    use super::{Shown, is_same_shape};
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
    fn what_files_show_of_others() {
        let shown = |text: &str| Shown::of(parse(text)).is_none_or(|shown| shown.has("./b"));
        for text in [
            "import { b } from './b'; export const a = b;",
            "import { c as b } from './b'; export class A { private a = b(); }",
            "import * as b from './b'; export class A { constructor(a: b.B) {} }",
            "import b from './b'; const a = b; export function f(): typeof a { return a; }",
            "import type { B } from './b'; export function f(b: B): void {}",
            "import { B } from './b'; export class A extends B {}",
            "import { b } from './b'; export const a = { b };",
            "import { b } from './b'; export function f() { return b(); }",
            "import { 'x' as b } from './b'; export { b };",
            "import b = require('./b'); export type A = b.B;",
            "export * from './b';",
            "export { b } from './b';",
            "export type A = import('./b').B;",
            "export const a = () => import('./b');",
            "/// <reference path='./b' />",
            "import { b } from './b'; export const a = ;",
        ] {
            assert!(shown(text), "{text}");
        }
        for text in [
            "import './b'; export const a = 1;",
            "import { b } from './b'; export function f(): number { return b(); }",
            "import { b } from './b'; export class A { m() { b(); } }",
            "import { B } from './b'; @C({ imports: [B] }) export class A {}",
            "import { b } from './b'; import { c } from './c'; export const a: number = b, d = c;",
        ] {
            assert!(!shown(text), "{text}");
        }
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
            (
                "import { a } from 'a';\nexport const b = a;",
                "import { a } from 'a';\nimport { c } from 'c';\nimport 'd';\nexport const b = a;",
            ),
            (
                "import a from 'a'; export {};",
                "import * as b from '//b' with { type: 'x' }; export {};",
            ),
        ] {
            assert!(!is_seen(old, new), "{old} -> {new}");
        }
    }

    #[test]
    fn what_other_files_see() {
        for (old, new) in [
            ("export const a = 1;", "export const a = 2;"),
            ("import { a } from 'a'; export { a };", "import { a } from 'b'; export { a };"),
            ("import { a } from 'a'; export { a };", "import { b as a } from 'a'; export { a };"),
            ("const a = 1; const b = 2;", "import 'a'; const a = 1; const b = 2;"),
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
