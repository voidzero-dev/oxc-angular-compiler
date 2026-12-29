//! Adjust TypeScript enum patterns for tree-shaking.
//!
//! TypeScript compiles an enum to a variable and a function call that fills it. Bundlers cannot
//! drop that call when the enum is unused, since it is not marked as pure.
//!
//! ## Transformation
//!
//! Before (TypeScript enum output):
//! ```javascript
//! var MyEnum;
//! (function (MyEnum) {
//!     MyEnum[MyEnum["Foo"] = 0] = "Foo";
//!     MyEnum[MyEnum["Bar"] = 1] = "Bar";
//! })(MyEnum || (MyEnum = {}));
//! ```
//!
//! After:
//! ```javascript
//! var MyEnum = /* @__PURE__ */ (function (MyEnum) {
//!     MyEnum[MyEnum["Foo"] = 0] = "Foo";
//!     MyEnum[MyEnum["Bar"] = 1] = "Bar";
//! ; return MyEnum;})(MyEnum || {});
//! ```
//!
//! As in the Angular CLI, only a function whose body is nothing but assignments of pure values is
//! an enum: a namespace (`const c = register(); Utils.c = c;`) keeps its side effects. The variable
//! may have another name than the parameter (`MyEnum$1`, from scope hoisting), and the argument may
//! also assign an export (`X || (exports.X = X = {})`) or merge with a namespace
//! (`X || (X = NS.X || (NS.X = {}))`).

use oxc_ast::ast::{
    Argument, AssignmentTarget, BindingPattern, CallExpression, Declaration, Expression,
    LogicalOperator, Statement, VariableDeclaration, VariableDeclarationKind,
};
use oxc_span::GetSpan;

use super::{Edit, PURE_ANNOTATION, purity::is_pure};

/// Collect the edits for the enums of one statement list.
pub(super) fn adjust_typescript_enums(
    statements: &[Statement<'_>],
    source: &str,
    edits: &mut Vec<Edit>,
) {
    for pair in statements.windows(2) {
        let Some((name, name_end)) = enum_variable(&pair[0]) else { continue };
        let Statement::ExpressionStatement(statement) = &pair[1] else { continue };
        let Expression::CallExpression(call) = statement.expression.without_parentheses() else {
            continue;
        };
        let Some((parameter, body_end)) = enum_function(call) else { continue };
        let [argument] = call.arguments.as_slice() else { continue };
        let Some(argument_edits) = enum_argument(argument, name) else { continue };

        // The call becomes the initializer of the variable. What stood between the two
        // statements, the `;` and any comment, goes after it.
        let between = &source[name_end as usize..statement.span.start as usize];
        let mut tail = if between.contains('/') { between } else { between.trim_end() }.to_string();
        if !tail.starts_with(';') {
            tail.insert(0, ';');
        }
        edits.push(Edit::replace(name_end, call.span.start, format!(" = {PURE_ANNOTATION}")));
        edits.push(Edit::insert(body_end - 1, format!("; return {parameter};")));
        edits.extend(argument_edits);
        edits.push(Edit::replace(call.span.end, statement.span.end, tail).with_priority(1));
    }
}

/// The name and the end of the name in `var X;` or `export var X;`.
fn enum_variable<'a>(statement: &'a Statement<'a>) -> Option<(&'a str, u32)> {
    let declaration: &VariableDeclaration<'a> = match statement {
        Statement::VariableDeclaration(declaration) => declaration,
        Statement::ExportDeclaration(export) => match &export.declaration {
            Declaration::VariableDeclaration(declaration) => declaration,
            _ => return None,
        },
        _ => return None,
    };
    if declaration.kind != VariableDeclarationKind::Var {
        return None;
    }
    let [declarator] = declaration.declarations.as_slice() else { return None };
    match &declarator.id {
        BindingPattern::BindingIdentifier(id) if declarator.init.is_none() => {
            Some((id.name.as_str(), id.span.end))
        }
        _ => None,
    }
}

/// The parameter name and the end of the body of the called function, when it is
/// `function (X) { … }` and its body only assigns pure values.
fn enum_function<'a>(call: &'a CallExpression<'a>) -> Option<(&'a str, u32)> {
    let Expression::FunctionExpression(function) = call.callee.without_parentheses() else {
        return None;
    };
    if function.generator || function.r#async || function.params.rest.is_some() {
        return None;
    }
    let [parameter] = function.params.items.as_slice() else { return None };
    let BindingPattern::BindingIdentifier(name) = &parameter.pattern else { return None };
    let body = function.body.as_ref()?;
    let only_assigns_pure_values = body.directives.is_empty()
        && !body.statements.is_empty()
        && body.statements.iter().all(|statement| {
            let Statement::ExpressionStatement(statement) = statement else { return false };
            matches!(
                statement.expression.without_parentheses(),
                Expression::AssignmentExpression(assignment) if is_pure(&assignment.right)
            )
        });
    (parameter.initializer.is_none() && only_assigns_pure_values)
        .then(|| (name.name.as_str(), body.span.end))
}

/// The edits that turn the argument `X || (X = {})` into `X || {}`, since the variable is assigned
/// by its declaration. No edits when it assigns something else first (`exports.X = X = {}`).
fn enum_argument(argument: &Argument<'_>, name: &str) -> Option<Vec<Edit>> {
    let Expression::LogicalExpression(logical) = argument.as_expression()?.without_parentheses()
    else {
        return None;
    };
    if logical.operator != LogicalOperator::Or
        || !matches!(logical.left.without_parentheses(), Expression::Identifier(id) if id.name == name)
    {
        return None;
    }
    let Expression::AssignmentExpression(assignment) = logical.right.without_parentheses() else {
        return None;
    };
    if !matches!(assignment.left, AssignmentTarget::AssignmentTargetIdentifier(_)) {
        return Some(vec![]);
    }
    let value = &assignment.right;
    let binds_tighter = match value {
        Expression::LogicalExpression(logical) => logical.operator == LogicalOperator::Or,
        Expression::ObjectExpression(_)
        | Expression::Identifier(_)
        | Expression::ParenthesizedExpression(_)
        | Expression::StaticMemberExpression(_)
        | Expression::ComputedMemberExpression(_)
        | Expression::CallExpression(_) => true,
        _ => false,
    };
    let (open, close) = if binds_tighter { ("", "") } else { ("(", ")") };
    let (outer, inner) = (logical.right.span(), value.span());
    Some(vec![
        Edit::replace(outer.start, inner.start, open.to_string()),
        Edit::replace(inner.end, outer.end, close.to_string()),
    ])
}

#[cfg(test)]
mod tests {
    use oxc_allocator::Allocator;

    use crate::optimizer::{OptimizeOptions, optimize};

    fn transform(code: &str) -> String {
        let options = OptimizeOptions { adjust_enums: true, ..OptimizeOptions::default() };
        optimize(&Allocator::default(), code, "x.mjs", options).code
    }

    #[test]
    fn test_transform_basic_enum() {
        let code = r#"var MyEnum;
(function(MyEnum) {
    MyEnum[MyEnum["Foo"] = 0] = "Foo";
    MyEnum[MyEnum["Bar"] = 1] = "Bar";
})(MyEnum || (MyEnum = {}));"#;

        let result = transform(code);
        assert!(result.contains("/* @__PURE__ */"));
        assert!(result.contains("var MyEnum = "));
        assert!(result.contains("return MyEnum;"));
        assert!(result.contains(")(MyEnum || {})"));
    }

    #[test]
    fn test_no_transform_non_enum() {
        let code = r#"var x = 5;
console.log(x);"#;

        let result = transform(code);
        assert!(!result.contains("/* @__PURE__ */"));
    }

    #[test]
    fn test_transform_enum_with_strings() {
        let code = r#"var Status;
(function(Status) {
    Status["Active"] = "ACTIVE";
    Status["Inactive"] = "INACTIVE";
})(Status || (Status = {}));"#;

        let result = transform(code);
        assert!(result.contains("/* @__PURE__ */"));
    }
}
