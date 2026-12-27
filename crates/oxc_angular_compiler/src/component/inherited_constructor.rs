//! The constructor of a derived class that declares none, where class fields
//! become assignments (`useDefineForClassFields: false`).
//!
//! `tsc` writes it as
//!
//! ```js
//! class B extends A { constructor() { super(...arguments); this.x = 1; } }
//! ```
//!
//! which Angular's runtime compiler recognizes by its text (`isDelegateCtor` in
//! core/src/reflection/reflection_capabilities.ts) as a constructor that is
//! inherited, with the dependencies of `A`. oxc's transformer, which Vite runs
//! on AOT output too, writes `constructor(..._args) { super(..._args); }`: to
//! Angular a constructor of its own without a dependency, so `A` gets
//! `undefined` for each of them. That happens wherever Angular compiles in the
//! browser: in JIT mode, for a class with `jit: true`, and for an AOT class
//! that a `TestBed` override compiles again. The transformer keeps a
//! constructor that is there, so it is written before it runs.

use oxc_ast::ast::{
    Argument, CallExpression, Class, ClassElement, Decorator, Expression, FormalParameterKind,
    FormalParameters, Function, FunctionBody, FunctionType, IdentifierReference,
    MethodDefinitionKind, MethodDefinitionType, Program, PropertyDefinitionType, PropertyKey,
    Statement, Super,
};
use oxc_ast::builder::AstBuilder;
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_span::SPAN;

use crate::directive::{StringConsts, find_angular_class_decorator, is_angular_core_decorator};
use crate::optimizer::Edit;

/// Whether `class` needs a constructor for its fields, which it inherits.
/// `#private` fields and accessors stay in the class.
fn inherits_constructor_with_fields(class: &Class<'_>) -> bool {
    let Some(heritage) = &class.heritage else { return false };
    !class.declare
        && !matches!(heritage.expression.get_inner_expression(), Expression::NullLiteral(_))
        && crate::util::find_constructor(class).is_none()
        && class.body.body.iter().any(|element| {
            matches!(element, ClassElement::PropertyDefinition(field)
                if !field.r#static
                    && !field.declare
                    && field.r#type == PropertyDefinitionType::PropertyDefinition
                    && field.value.is_some()
                    && !matches!(field.key, PropertyKey::PrivateIdentifier(_)))
        })
}

/// Writes the constructors into `program`, whose classes are lowered next.
pub(super) fn add_inherited_constructors<'a>(program: &mut Program<'a>, ast: AstBuilder<'a>) {
    struct Constructors<'a> {
        ast: AstBuilder<'a>,
    }
    impl<'a> VisitMut<'a> for Constructors<'a> {
        fn visit_class(&mut self, class: &mut Class<'a>) {
            if inherits_constructor_with_fields(class) {
                class.body.body.insert(0, delegating_constructor(&self.ast));
            }
            walk_mut::walk_class(self, class);
        }
    }
    Constructors { ast }.visit_program(program);
}

/// `constructor() { super(...arguments); }`
fn delegating_constructor<'a>(ast: &AstBuilder<'a>) -> ClassElement<'a> {
    let arguments = Expression::Identifier(IdentifierReference::boxed(SPAN, "arguments", ast));
    let call = Expression::CallExpression(CallExpression::boxed(
        SPAN,
        Expression::Super(Super::boxed(SPAN, ast)),
        None,
        [Argument::new_spread_element(SPAN, arguments, ast)],
        false,
        ast,
    ));
    let body = [Statement::new_expression_statement(SPAN, call, ast)];
    let params =
        FormalParameters::boxed(SPAN, FormalParameterKind::UniqueFormalParameters, [], None, ast);
    let function = Function::boxed(
        SPAN,
        FunctionType::FunctionExpression,
        None,
        false,
        false,
        false,
        None,
        None,
        params,
        None,
        Some(FunctionBody::boxed(SPAN, [], body, ast)),
        ast,
    );
    ClassElement::new_method_definition(
        SPAN,
        MethodDefinitionType::MethodDefinition,
        [],
        PropertyKey::new_static_identifier(SPAN, "constructor", ast),
        function,
        MethodDefinitionKind::Constructor,
        false,
        false,
        false,
        None,
        ast,
    )
}

/// The edits that write the constructors into the source of `program`, whose
/// classes another transform lowers. It lists a constructor that is there as
/// `design:paramtypes` of a class that keeps a decorator, with
/// `emitDecoratorMetadata`: then `metadata_consts` are the program's.
pub(super) fn inherited_constructor_edits(
    program: &Program<'_>,
    metadata_consts: Option<&StringConsts<'_>>,
) -> Vec<Edit> {
    struct Constructors<'c, 's> {
        edits: Vec<Edit>,
        metadata_consts: Option<&'c StringConsts<'s>>,
    }
    impl<'a> Visit<'a> for Constructors<'_, '_> {
        fn visit_class(&mut self, class: &Class<'a>) {
            if inherits_constructor_with_fields(class)
                && !self.metadata_consts.is_some_and(|consts| is_for_another_package(class, consts))
            {
                let text = " constructor() { super(...arguments); }".to_string();
                // Before a decorator that is removed there.
                self.edits.push(Edit::insert(class.body.span.start + 1, text).with_priority(1));
            }
            walk::walk_class(self, class);
        }

        // Its text is removed, or moved as it is.
        fn visit_decorator(&mut self, _: &Decorator<'a>) {}
    }
    let mut constructors = Constructors { edits: Vec::new(), metadata_consts };
    constructors.visit_program(program);
    constructors.edits
}

/// Whether the constructor of `class` is for another package: its decorator's
/// metadata lists it, and an empty list hides the one of the base class from
/// that package's dependency injection. TypeScript writes no list for a
/// constructor that it adds. An Angular class that `TestBed` can compile again,
/// or that has `jit: true`, needs the text all the same: Angular looks at it
/// before any metadata.
///
/// Without the text, a class derived from this one that Angular compiles in the
/// browser gets no dependencies through it.
fn is_for_another_package(class: &Class<'_>, consts: &StringConsts<'_>) -> bool {
    let is_angular =
        |name: &&str| find_angular_class_decorator(&class.decorators, name, consts).is_some();
    class.decorators.iter().any(|decorator| !is_angular_core_decorator(decorator, Some(consts)))
        && !["Component", "Directive", "Pipe", "NgModule"].iter().any(is_angular)
}
