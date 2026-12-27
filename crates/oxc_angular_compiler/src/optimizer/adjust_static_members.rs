//! Adjust Angular static members for tree-shaking.
//!
//! This transformation wraps Angular class definitions and their static members
//! in pure IIFEs to enable tree-shaking. Without this, bundlers cannot remove
//! unused Angular components because static member assignments are seen as
//! potential side effects.
//!
//! ## Transformation
//!
//! Before:
//! ```javascript
//! let MyComponent = class MyComponent {};
//! MyComponent.ɵcmp = /* @__PURE__ */ ɵɵdefineComponent({...});
//! MyComponent.ɵfac = (t) => new (t || MyComponent)();
//! ```
//!
//! After:
//! ```javascript
//! let MyComponent = /* @__PURE__ */ (() => {
//!     let MyComponent = class MyComponent {};
//!     MyComponent.ɵcmp = /* @__PURE__ */ ɵɵdefineComponent({...});
//!     MyComponent.ɵfac = (t) => new (t || MyComponent)();
//!     return MyComponent;
//! })();
//! ```
//!
//! ## Static Members
//!
//! Angular static fields that trigger wrapping, whatever their value:
//! - `ɵcmp` - Component definition
//! - `ɵdir` - Directive definition
//! - `ɵfac` - Factory function
//! - `ɵinj` - Injector definition
//! - `ɵmod` - NgModule definition
//! - `ɵpipe` - Pipe definition
//! - `ɵprov` - Provider definition
//! - `INJECTOR_KEY` - Injector key
//!
//! Any other static field triggers it too when its value is pure. In a file without side effects
//! (`sideEffects: false` in its `package.json`), so do the `__decorate` calls TypeScript emits.
//!
//! Static members that are removed (the decorator metadata of older library builds):
//! - `ctorParameters` - Constructor parameters metadata
//! - `decorators` - Class decorators metadata
//! - `propDecorators` - Property decorators metadata

use oxc_ast::ast::{
    AssignmentTarget, BindingPattern, CallExpression, Class, ClassElement, Declaration,
    ExportDefaultDeclarationKind, Expression, PropertyKey, Statement, VariableDeclarationKind,
};
use oxc_span::GetSpan;

use super::{
    Edit, PURE_ANNOTATION,
    purity::{SourceText, is_pure_member_key, is_pure_static_value, is_pure_superclass},
};

/// Angular static fields that should trigger wrapping in a pure IIFE.
const ANGULAR_STATICS_TO_WRAP: &[&str] = &[
    "ɵcmp",         // Component definition
    "ɵdir",         // Directive definition
    "ɵfac",         // Factory function
    "ɵinj",         // Injector definition
    "ɵmod",         // NgModule definition
    "ɵpipe",        // Pipe definition
    "ɵprov",        // Provider definition
    "INJECTOR_KEY", // Injector key
];

/// How a class is declared in its statement list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DeclarationKind {
    /// `let X = class X {}` (or const/var): wrapped as `let X = (() => { let X = class X {}; …; return X; })()`
    Variable,
    /// `class X {}`, or `export class X {}`: wrapped as `[export] let X = (() => { class X {} …; return X; })()`
    Declaration,
    /// `export default class X {}`: wrapped like a declaration, and exported after it
    DefaultExport,
}

/// A class that a statement declares.
struct DeclaredClass<'a> {
    name: &'a str,
    kind: DeclarationKind,
    class: &'a Class<'a>,
    /// Where the statement starts, without its `export`.
    start: u32,
    /// Where the statement ends.
    end: u32,
}

/// Collect the edits for the classes of one statement list. `wrap_decorators` is set for a file
/// without side effects.
pub(super) fn adjust_static_members(
    statements: &[Statement<'_>],
    source: SourceText<'_>,
    wrap_decorators: bool,
    edits: &mut Vec<Edit>,
) {
    for (index, statement) in statements.iter().enumerate() {
        let Some(declared) = declared_class(statement) else { continue };
        let siblings =
            class_siblings(&statements[index + 1..], declared.name, source, wrap_decorators, edits);
        // decorators run when the class is defined, and `@dec export let X = …` would not parse
        if siblings.side_effects || !declared.class.decorators.is_empty() {
            continue;
        }
        // Like the Angular CLI: static members after the class, or inside it, that are all safe to wrap
        let wrap = match class_static_members_wrappable(declared.class, source) {
            Some(members_wrap) => siblings.end.is_some() || members_wrap,
            None => false,
        };
        if wrap {
            wrap_class(&declared, siblings.end, source, edits);
        } else if declared.kind == DeclarationKind::DefaultExport {
            // The CLI splits these too, wrapped or not.
            edits.push(Edit::delete(declared.start, declared.class.span.start));
            let export = format!("\nexport {{ {} as default }};", declared.name);
            edits.push(Edit::insert(declared.end, export).with_priority(1));
        }
    }
}

/// The class a statement declares, if any.
fn declared_class<'a>(statement: &'a Statement<'a>) -> Option<DeclaredClass<'a>> {
    let declaration = |class: &'a Class<'a>, kind, start| {
        let name = class.id.as_ref()?.name.as_str();
        Some(DeclaredClass { name, kind, class, start, end: class.span.end })
    };
    match statement {
        Statement::VariableDeclaration(variable) => {
            let [declarator] = variable.declarations.as_slice() else { return None };
            let (BindingPattern::BindingIdentifier(id), Some(Expression::ClassExpression(class))) =
                (&declarator.id, &declarator.init)
            else {
                return None;
            };
            // `using X = class {}` calls `X[Symbol.dispose]`
            if !matches!(
                variable.kind,
                VariableDeclarationKind::Let
                    | VariableDeclarationKind::Const
                    | VariableDeclarationKind::Var
            ) {
                return None;
            }
            Some(DeclaredClass {
                name: id.name.as_str(),
                kind: DeclarationKind::Variable,
                class,
                start: variable.span.start,
                end: variable.span.end,
            })
        }
        Statement::ClassDeclaration(class) => {
            declaration(class, DeclarationKind::Declaration, class.span.start)
        }
        Statement::ExportDeclaration(export) => {
            let Declaration::ClassDeclaration(class) = &export.declaration else { return None };
            declaration(class, DeclarationKind::Declaration, class.span.start)
        }
        Statement::ExportDefaultDeclaration(export) => {
            let ExportDefaultDeclarationKind::ClassDeclaration(class) = &export.declaration else {
                return None;
            };
            declaration(class, DeclarationKind::DefaultExport, export.span.start)
        }
        _ => None,
    }
}

/// What the statements after a class do to it.
#[derive(Default)]
struct ClassSiblings {
    /// End of the last statement that belongs inside the wrapper.
    end: Option<u32>,
    /// One of them can have side effects: wrapping would let it go with an unused class.
    side_effects: bool,
}

/// The Angular CLI's scan of the statements after a class: assignments of its members and
/// `__decorate` calls belong to it, and any other statement ends the scan. Pushes the edits that
/// remove decorator metadata.
fn class_siblings(
    statements: &[Statement<'_>],
    class_name: &str,
    source: SourceText<'_>,
    wrap_decorators: bool,
    edits: &mut Vec<Edit>,
) -> ClassSiblings {
    let mut siblings = ClassSiblings::default();
    for statement in statements {
        let Statement::ExpressionStatement(statement) = statement else { break };
        let safe = match &statement.expression {
            // `__decorate([…], X.prototype, "member", null);`
            Expression::CallExpression(call) if is_decorate_call(call) => wrap_decorators,
            Expression::AssignmentExpression(assignment) => match &assignment.left {
                // `X = __decorate([…], X);`
                AssignmentTarget::AssignmentTargetIdentifier(id)
                    if id.name == class_name
                        && matches!(&assignment.right, Expression::CallExpression(call) if is_decorate_call(call)) =>
                {
                    wrap_decorators
                }
                // `X.member = …;`
                AssignmentTarget::StaticMemberExpression(member) if matches!(&member.object, Expression::Identifier(id) if id.name == class_name) =>
                {
                    let name = member.property.name.as_str();
                    if is_decorator_metadata(name, &assignment.right) {
                        edits.push(Edit::delete(statement.span.start, statement.span.end));
                        continue;
                    }
                    can_wrap_property(name, &assignment.right, source)
                }
                _ => break,
            },
            _ => break,
        };
        if safe {
            siblings.end = Some(statement.span.end);
        } else {
            siblings.side_effects = true;
        }
    }
    siblings
}

fn is_decorate_call(call: &CallExpression<'_>) -> bool {
    matches!(&call.callee, Expression::Identifier(id) if id.name == "__decorate")
}

/// The Angular CLI's `angularStaticsToElide`: decorator metadata that only the JIT compiler reads.
fn is_decorator_metadata(name: &str, value: &Expression<'_>) -> bool {
    match name {
        "ctorParameters" => matches!(
            value,
            Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_)
        ),
        "decorators" => matches!(value, Expression::ArrayExpression(_)),
        "propDecorators" => matches!(value, Expression::ObjectExpression(_)),
        _ => false,
    }
}

/// Wrap a class, and the statements after it up to `siblings_end`, in a pure IIFE. Only inserts
/// around them, so other edits inside stay valid.
fn wrap_class(
    declared: &DeclaredClass<'_>,
    siblings_end: Option<u32>,
    source: SourceText<'_>,
    edits: &mut Vec<Edit>,
) {
    let name = declared.name;
    let is_variable = declared.kind == DeclarationKind::Variable;
    let class_start = declared.class.span.start;
    edits.push(if is_variable {
        Edit::insert(class_start, format!("{PURE_ANNOTATION}(() => {{\nlet {name} = "))
    } else {
        // The start differs from the class's for `export default` only, which goes to the end.
        let head = format!("let {name} = {PURE_ANNOTATION}(() => {{\n");
        Edit::replace(declared.start, class_start, head)
    });

    let end = siblings_end.unwrap_or(declared.end);
    // a variable statement keeps its own `;` inside the arrow function
    let separator =
        if is_variable && !source.text[..end as usize].ends_with(';') { ";" } else { "" };
    let export = if declared.kind == DeclarationKind::DefaultExport {
        format!("\nexport {{ {name} as default }};")
    } else {
        String::new()
    };
    edits.push(
        Edit::insert(end, format!("{separator}\n  return {name};\n}})();{export}"))
            .with_priority(1),
    );
}

/// The Angular CLI's `analyzeClassStaticProperties`, run for every class: `None` when defining the class can have
/// side effects, else whether its static members alone make it worth wrapping. Every static property, and every nonempty static block, is
/// `this.<name> = …` holding an Angular definition or a value without side effects. Private and computed static
/// fields and other static blocks are not wrapped. Unlike the CLI, an impure superclass or computed key also keeps
/// the class out: both run when the class is defined, and the pure wrapper would let them be dropped.
fn class_static_members_wrappable(class: &Class<'_>, source: SourceText<'_>) -> Option<bool> {
    if class.heritage.as_ref().is_some_and(|h| {
        !source.has_static_pure_comment(h.expression.span().start)
            && !is_pure_superclass(&h.expression)
    }) {
        return None;
    }
    let mut should_wrap = false;
    for element in &class.body.body {
        if element.computed()
            && element
                .property_key()
                .and_then(PropertyKey::as_expression)
                .is_none_or(|key| !is_pure_member_key(key))
        {
            return None;
        }
        // decorators on members run when the class is defined
        let decorated = match element {
            ClassElement::MethodDefinition(m) => !m.decorators.is_empty(),
            ClassElement::PropertyDefinition(p) => !p.decorators.is_empty(),
            ClassElement::AccessorProperty(a) => !a.decorators.is_empty(),
            _ => false,
        };
        if decorated {
            return None;
        }
        match element {
            ClassElement::PropertyDefinition(prop) if prop.r#static => {
                let PropertyKey::StaticIdentifier(key) = &prop.key else { return None };
                match &prop.value {
                    None => should_wrap = true,
                    Some(value) if can_wrap_property(key.name.as_str(), value, source) => {
                        should_wrap = true;
                    }
                    Some(_) => return None,
                }
            }
            ClassElement::StaticBlock(block) => {
                let stmt = match block.body.as_slice() {
                    [] => continue,
                    [Statement::ExpressionStatement(stmt)] => stmt,
                    _ => return None,
                };
                let Expression::AssignmentExpression(assign) = &stmt.expression else {
                    return None;
                };
                let AssignmentTarget::StaticMemberExpression(member) = &assign.left else {
                    return None;
                };
                if !matches!(member.object, Expression::ThisExpression(_)) {
                    return None;
                }
                if can_wrap_property(member.property.name.as_str(), &assign.right, source) {
                    should_wrap = true;
                } else {
                    return None;
                }
            }
            // `static accessor x = …` runs its initializer when the class is defined, and the CLI does not check it
            ClassElement::AccessorProperty(accessor)
                if accessor.r#static && accessor.value.is_some() =>
            {
                return None;
            }
            _ => {}
        }
    }
    Some(should_wrap)
}

/// The Angular CLI's `canWrapProperty`: an Angular definition, a value marked pure, or a pure expression
fn can_wrap_property(name: &str, value: &Expression<'_>, source: SourceText<'_>) -> bool {
    ANGULAR_STATICS_TO_WRAP.contains(&name)
        || source.has_static_pure_comment(value.span().start)
        || is_pure_static_value(value)
}

#[cfg(test)]
mod tests {
    use oxc_allocator::Allocator;

    use crate::optimizer::{OptimizeOptions, optimize};

    fn transform(code: &str) -> String {
        let options = OptimizeOptions { wrap_static_members: true, ..OptimizeOptions::default() };
        optimize(&Allocator::default(), code, "x.mjs", options).code
    }

    #[test]
    fn test_wrap_class_with_static_members() {
        let code = r#"let MyComponent = class MyComponent {};
MyComponent.ɵcmp = defineComponent({});
MyComponent.ɵfac = (t) => new (t || MyComponent)();"#;

        let result = transform(code);
        assert!(result.contains("/* @__PURE__ */ (() => {"));
        assert!(result.contains("return MyComponent;"));
        assert!(result.contains("})()"));
    }

    /// Any static member with a pure value makes the class worth wrapping, as in the CLI.
    #[test]
    fn wraps_class_with_pure_static_member_after_it() {
        assert_eq!(
            transform("let MyClass = class MyClass {};\nMyClass.someOtherStatic = 123;"),
            "let MyClass = /* @__PURE__ */ (() => {\nlet MyClass = class MyClass {};\nMyClass.someOtherStatic = 123;\n  return MyClass;\n})();"
        );
        assert_eq!(
            transform("class A {}\nA.decorators = other;"),
            "let A = /* @__PURE__ */ (() => {\nclass A {}\nA.decorators = other;\n  return A;\n})();"
        );
        let code = "class A {}\nA.someOtherStatic = 123;\nA.other = register();";
        assert_eq!(transform(code), code);
    }

    #[test]
    fn test_wrap_directive() {
        let code = r#"let MyDirective = class MyDirective {};
MyDirective.ɵdir = defineDirective({});
MyDirective.ɵfac = (t) => new (t || MyDirective)();"#;

        let result = transform(code);
        assert!(result.contains("/* @__PURE__ */ (() => {"));
    }

    #[test]
    fn test_wrap_pipe() {
        let code = r#"let MyPipe = class MyPipe {};
MyPipe.ɵpipe = definePipe({});
MyPipe.ɵfac = (t) => new (t || MyPipe)();"#;

        let result = transform(code);
        assert!(result.contains("/* @__PURE__ */ (() => {"));
    }

    #[test]
    fn test_wrap_injectable() {
        let code = r#"let MyService = class MyService {};
MyService.ɵprov = defineProvider({});
MyService.ɵfac = (t) => new (t || MyService)();"#;

        let result = transform(code);
        assert!(result.contains("/* @__PURE__ */ (() => {"));
    }

    /// The linker's output form: Angular definitions in static blocks inside the class
    #[test]
    fn wraps_class_with_angular_definitions_in_static_blocks() {
        let code = r#"class ButtonComponent {
    constructor() { this.size = 1; }
    static { this.ɵfac = function ButtonComponent_Factory(t) { return new (t || ButtonComponent)(); }; }
    static { this.ɵcmp = (() => { return i0.ɵɵdefineComponent({ type: ButtonComponent }); })(); }
}
export { ButtonComponent };"#;
        let result = transform(code);
        assert!(
            result.starts_with(
                "let ButtonComponent = /* @__PURE__ */ (() => {\nclass ButtonComponent {"
            ),
            "{result}"
        );
        assert!(
            result.contains("return ButtonComponent;\n})();\nexport { ButtonComponent };"),
            "{result}"
        );
    }

    #[test]
    fn wraps_exported_class_declarations() {
        let code =
            "export class A {\n    static { this.ɵprov = i0.ɵɵdefineInjectable({ token: A }); }\n}";
        let result = transform(code);
        assert_eq!(
            result,
            "export let A = /* @__PURE__ */ (() => {\nclass A {\n    static { this.ɵprov = i0.ɵɵdefineInjectable({ token: A }); }\n}\n  return A;\n})();"
        );
    }

    /// Deepkit's runtime type: an array of strings and functions
    #[test]
    fn wraps_pure_static_values() {
        let code = r#"class T {
    static { this.__type = ['x', function () { return 1; }, () => T, 'P"0!']; }
    static count = 0;
}"#;
        assert!(transform(code).contains("/* @__PURE__ */ (() => {"));
    }

    #[test]
    fn keeps_static_members_with_side_effects() {
        for code in [
            "class A {\n    static { this.x = register(A); }\n}",
            "class A {\n    static { register(A); this.ɵfac = f; }\n}",
            "class A {\n    static { window.a = 1; }\n}",
            "class A {\n    static x = sideEffect();\n}",
            "class A {\n    static [key] = 1;\n}",
        ] {
            assert_eq!(transform(code), code, "must not wrap: {code}");
        }
    }

    /// Reads of names and members are pure for the CLI
    #[test]
    fn wraps_static_members_that_read_names_and_members() {
        for code in [
            "class A {\n    static x = undeclaredGlobal;\n}",
            "import { registry } from 'x';\nclass A { static x = registry.value; }",
            "class A { static x = a.b['c'][d]; static y = { [k]: a.b }; }",
        ] {
            assert!(transform(code).contains("let A = /* @__PURE__ */ (() => {"), "{code}");
        }
        for code in ["class A { static x = a[f()]; }", "class A { static x = { [f()]: 1 }; }"] {
            assert_eq!(transform(code), code, "must not wrap: {code}");
        }
    }

    #[test]
    fn marked_pure_static_values_wrap() {
        let code = "class A {\n    static x = /* @__PURE__ */ make();\n}";
        assert!(transform(code).contains("/* @__PURE__ */ (() => {"));
    }

    /// A class whose body has an `=` (a constructor assignment) with downleveled statics after it
    #[test]
    fn wraps_class_declaration_with_assignments_inside() {
        let code = "class A {\n    constructor() { this.a = 1; }\n}\nA.ɵfac = function (t) { return new (t || A)(); };\nA.ɵcmp = defineComponent({});";
        let result = transform(code);
        assert!(result.starts_with("let A = /* @__PURE__ */ (() => {\nclass A {"), "{result}");
        assert!(result.ends_with("A.ɵcmp = defineComponent({});\n  return A;\n})();"), "{result}");
    }

    #[test]
    fn class_definition_side_effects_stay() {
        // each of these runs code when the class is defined, so a pure wrapper could drop it
        for code in [
            "class A { static x = 0; static #r = register(); }",
            "class A { static x = 0; static { register(A); } }",
            "let y; class A { static x = 0; static { y = register(); } }",
            "class A { static x = 0; static { this[key()] = 1; } }",
            "class A extends registerBase() { static x = 0; }",
            "class A { static x = 0; [register()]() {} }",
            "class A { static x = 0; [register()] = 1; }",
            "class A { static x = 0; static accessor y = register(); }",
            // the same with a downleveled Angular static after the class
            "class A extends registerBase() {}\nA.ɵfac = f;",
            "class A {\n    static x = register();\n}\nA.ɵfac = f;",
            "class A {\n    static { register(A); }\n}\nA.ɵfac = f;",
            // a member read could run a getter, a computed key could call `toString`, a member decorator runs.
            // The CLI wraps the first two: it checks neither superclasses nor keys.
            "import * as ns from 'x';\nclass A extends ns.Base { static x = 0; }",
            "class A { static x = 0; [{ toString() { register(); return 'm'; } }]() {} }",
            "class A { @register method() {} static x = 0; }",
        ] {
            assert_eq!(transform(code), code, "{code}");
        }
        // decorated classes stay too: `@dec export let A = …` would not parse
        let code = "@dec export class A {\n    static ɵfac = f;\n}";
        assert_eq!(transform(code), code);
        // pure superclasses, computed keys and values still wrap
        for code in [
            "class B {}\nclass A extends B { static x = 0; ['k']() {} }",
            "import { Base } from 'x';\nconst K = Symbol();\nclass A extends Base { static x = 0; *[Symbol.iterator]() {} [`k`]() {} [K]; }",
            "class A extends /* @__PURE__ */ mixin() { static x = 0; }",
            "let a, b;\nclass A { static x = a || b; static y = undefined; }",
        ] {
            assert!(transform(code).contains("/* @__PURE__ */"), "{code}");
        }
    }

    #[test]
    fn plain_classes_stay() {
        let code = "class A {\n    method() { return 1; }\n}";
        assert_eq!(transform(code), code);
    }

    #[test]
    fn removes_decorator_metadata() {
        assert_eq!(
            transform(
                "class A {}\nA.ɵfac = f;\nA.ctorParameters = () => [];\nA.decorators = [{ type: Pipe }];\nA.propDecorators = { x: [{ type: Input }] };\nfoo();"
            ),
            "let A = /* @__PURE__ */ (() => {\nclass A {}\nA.ɵfac = f;\n  return A;\n})();\n\n\n\nfoo();"
        );
        // also when the class stays as it is
        assert_eq!(
            transform("class A {}\nA.decorators = [{ type: Pipe }];\nA.x = foo();"),
            "class A {}\n\nA.x = foo();"
        );
    }

    #[test]
    fn wraps_default_exported_classes() {
        assert_eq!(
            transform("export default class A {}\nA.ɵfac = f;"),
            "let A = /* @__PURE__ */ (() => {\nclass A {}\nA.ɵfac = f;\n  return A;\n})();\nexport { A as default };"
        );
        assert_eq!(transform("export default class A {}"), "class A {}\nexport { A as default };");
        for code in ["export default class A {}\nA.x = foo();", "export default class {}"] {
            assert_eq!(transform(code), code);
        }
    }

    #[test]
    fn keeps_the_keyword_of_a_variable() {
        assert_eq!(
            transform("const A = class {};\nA.ɵfac = f;"),
            "const A = /* @__PURE__ */ (() => {\nlet A = class {};\nA.ɵfac = f;\n  return A;\n})();"
        );
        assert_eq!(
            transform("var A = class { static ɵfac = f }"),
            "var A = /* @__PURE__ */ (() => {\nlet A = class { static ɵfac = f };\n  return A;\n})();"
        );
    }

    #[test]
    fn wraps_classes_in_functions_and_blocks() {
        assert_eq!(
            transform(
                "function f() { class A {}\nA.ɵfac = f; if (x) { class B {}\nB.ɵfac = f; } return A; }"
            ),
            "function f() { let A = /* @__PURE__ */ (() => {\nclass A {}\nA.ɵfac = f;\n  return A;\n})(); if (x) { let B = /* @__PURE__ */ (() => {\nclass B {}\nB.ɵfac = f;\n  return B;\n})(); } return A; }"
        );
    }

    /// Nothing between two wrapped classes: the end of the first comes before the start of the next
    #[test]
    fn wraps_adjacent_classes() {
        assert_eq!(
            transform("class A{static ɵfac=1}class B{static ɵfac=2}"),
            "let A = /* @__PURE__ */ (() => {\nclass A{static ɵfac=1}\n  return A;\n})();let B = /* @__PURE__ */ (() => {\nclass B{static ɵfac=2}\n  return B;\n})();"
        );
    }

    #[test]
    fn wraps_decorated_classes_only_without_side_effects() {
        let code = "let A = class A {};\n__decorate([Input()], A.prototype, \"x\", void 0);\nA = __decorate([Dec()], A);";
        assert_eq!(transform(code), code);
        let options = OptimizeOptions {
            wrap_static_members: true,
            wrap_decorators: true,
            ..OptimizeOptions::default()
        };
        assert_eq!(
            optimize(&Allocator::default(), code, "x.mjs", options).code,
            format!("let A = /* @__PURE__ */ (() => {{\n{code}\n  return A;\n}})();")
        );
    }
}
