//! The `bootstrap`, `declarations`, `imports` and `exports` of an
//! `@NgModule`, read like ngtsc's `resolveTypeList`.
//!
//! ngtsc evaluates each list: nested arrays, spreads and `const` lists are
//! flattened, and an entry that gives a `ModuleWithProviders`
//! (`Dep.forRoot()`, or a constant holding one) is listed as the NgModule it
//! names, not as written: `imports: [mwp, Holder.forRoot()]` becomes
//! `imports: [DepModule, DepModule]`. See
//! `NgModuleDecoratorHandler.resolveTypeList` and
//! `createModuleWithProvidersResolver` in
//! `packages/compiler-cli/src/ngtsc/annotations/ng_module/src/`.
//!
//! Oxc used to list the class a method is called on (`Holder`), which is
//! not an NgModule at all when another class holds the method, and to drop
//! spreads and namespace members. When a JIT linker inlines that list into
//! `ɵɵdefineNgModule`, the runtime gets a class that is no module and a
//! `ModuleWithProviders` object.
//!
//! The partial declaration lists what is read, and so do the full-mode
//! `bootstrap` and `ɵɵsetNgModuleScope` for a list whose entries were all read
//! (ngtsc lists the classes there too). A full-mode list with an entry Oxc
//! can't read stays as written: the runtime flattens it. The injector keeps the
//! raw entries (it needs their providers). In both modes, the lists are
//! wrapped in `() => [...]` like ngtsc does: when a name they list is
//! written after the NgModule (a class this file declares later, or an
//! import listed in a variable written later).
//!
//! A top-level entry that can't be read is listed by the class it names
//! (`Dep.forRoot()` as `Dep`), or as written when it names none. This file
//! reads what one file can tell. With cross-file analysis, a name of
//! another file is read by `CrossFileAnalyzer::read_imported_ref`.

use oxc_ast::ast::{
    ArrayExpressionElement, CallExpression, Class, ClassElement, Declaration, Expression, Function,
    MethodDefinitionKind, ObjectPropertyKind, Program, Statement, TSSignature, TSType, TSTypeName,
    TSTypeParameterDeclaration,
};
use oxc_ast_visit::Visit;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::LogicalOperator;

use crate::diagnostics::{ErrorCode, FatalError};
use crate::directive::{
    Evaluator, ForeignRef, RefKind, StringConsts, Value, config_property, decorator_args,
    try_unwrap_forward_ref,
};

use super::decorator::{find_ng_module_decorator, list_entry};

/// Where the NgModule of a `ModuleWithProviders` is written.
pub enum MwpModule<'b, 'a> {
    /// The `ngModule` value of a returned object literal, or a returned name
    /// (`return X`), which is the module itself.
    Value(&'b Expression<'a>),
    /// `T` of a `ModuleWithProviders<T>` return type.
    Type(&'b TSTypeName<'a>),
    /// `return Class.method(...)` (or `ns.Class.method(...)`): what that
    /// call gives. When ngtsc can't evaluate it either, it reads this
    /// method's return type instead: `fallback`, `None` when unsure.
    Call {
        namespace: Option<&'b str>,
        class: &'b str,
        method: &'b str,
        fallback: Option<MwpType<'b, 'a>>,
    },
    /// ngtsc can't evaluate the method, and its return type names no
    /// module. A method returning a call of it falls back to its own type.
    Dynamic,
}

/// What ngtsc reads from a method's return type.
#[derive(Clone, Copy)]
pub enum MwpType<'b, 'a> {
    /// `T` of `ModuleWithProviders<T>`.
    Module(&'b TSTypeName<'a>),
    /// No return type, or one that isn't a `ModuleWithProviders`.
    Dynamic,
}

/// What a call to a `ModuleWithProviders` method gives: a module, a value
/// ngtsc can't evaluate (`Dynamic`), or one Oxc can't tell (`Unknown`).
pub enum MwpRead<T> {
    Known(T),
    Dynamic,
    Unknown,
}

impl<T> MwpRead<T> {
    /// The module, if known.
    pub fn known(self) -> Option<T> {
        match self {
            Self::Known(module) => Some(module),
            Self::Dynamic | Self::Unknown => None,
        }
    }
}

/// The NgModule the static method `method` of `class` returns a
/// `ModuleWithProviders` of, read in ngtsc's order. Its evaluator first
/// runs a body that is a single `return` (`visitFunctionBody`): an object
/// literal with `ngModule` or a class there is the answer, and a call is
/// evaluated the same way. When that gives a dynamic value (any other body, `satisfies`,
/// a getter in the object...), `createModuleWithProvidersResolver` reads
/// the `ModuleWithProviders<T>` return type. `None` when unsure: a
/// parameter or type parameter in place of the module, or a value ngtsc
/// would evaluate further.
///
/// With overloads, ngtsc reads only the first declaration (the symbol's
/// `valueDeclaration`), whatever the call's arguments: a signature has no
/// body, so its return type decides.
pub fn static_method_ng_module<'b, 'a>(
    class: &'b Class<'a>,
    method: &str,
) -> Option<MwpModule<'b, 'a>> {
    returned_ng_module(static_method(class, method)?, class.type_parameters.as_deref())
}

/// The first declaration of the static method `method` of `class`.
pub fn static_method<'b, 'a>(class: &'b Class<'a>, method: &str) -> Option<&'b Function<'a>> {
    let method = class
        .body
        .body
        .iter()
        .find_map(|element| match element {
            ClassElement::MethodDefinition(m)
                if m.r#static
                    && !m.key.is_computed()
                    && m.key.static_name().is_some_and(|key| key == method) =>
            {
                Some(m)
            }
            _ => None,
        })
        .filter(|m| m.kind == MethodDefinitionKind::Method)?;
    Some(&method.value)
}

/// The NgModule a call of `function` gives a `ModuleWithProviders` of, read
/// like a static method's (see [`static_method_ng_module`]).
pub fn function_ng_module<'b, 'a>(function: &'b Function<'a>) -> Option<MwpModule<'b, 'a>> {
    returned_ng_module(function, None)
}

/// [`static_method_ng_module`] for `function`, a method of a class with
/// `class_type_params`.
fn returned_ng_module<'b, 'a>(
    function: &'b Function<'a>,
    class_type_params: Option<&TSTypeParameterDeclaration<'_>>,
) -> Option<MwpModule<'b, 'a>> {
    let is_param = |expr: &Expression<'_>| {
        // `param`, `param.X`: the value comes from the call's argument.
        let mut root = expr;
        while let Expression::StaticMemberExpression(member) = root {
            root = evaluated(&member.object);
        }
        matches!(root, Expression::Identifier(id) if function.params.items.iter().any(|param| {
            param.pattern.get_binding_identifiers().iter().any(|b| b.name == id.name)
        }))
    };
    let return_type = || return_type_module(class_type_params, function);
    if let Some(body) = &function.body
        && let [Statement::ReturnStatement(ret)] = body.statements.as_slice()
    {
        match evaluated(ret.argument.as_ref()?) {
            Expression::ObjectExpression(object) => match object_ng_module(object)? {
                ObjectModule::Value(value) if is_param(value) => return None,
                ObjectModule::Value(value) => return Some(MwpModule::Value(value)),
                ObjectModule::Dynamic => {}
            },
            Expression::CallExpression(call) => {
                let (namespace, class, method) = static_call(call)?;
                if is_param(evaluated(&call.callee)) {
                    return None;
                }
                return Some(MwpModule::Call { namespace, class, method, fallback: return_type() });
            }
            value @ (Expression::Identifier(_) | Expression::StaticMemberExpression(_)) => {
                return (!is_param(value)).then_some(MwpModule::Value(value));
            }
            Expression::TSSatisfiesExpression(_)
            | Expression::TSTypeAssertion(_)
            | Expression::TSInstantiationExpression(_) => {}
            _ => return None,
        }
    }
    match return_type()? {
        MwpType::Module(name) => Some(MwpModule::Type(name)),
        MwpType::Dynamic => Some(MwpModule::Dynamic),
    }
}

/// What ngtsc reads from the return type of `function`, a method of a class
/// with `class_type_params`; `None` for a type parameter in place of the
/// module.
fn return_type_module<'b, 'a>(
    class_type_params: Option<&TSTypeParameterDeclaration<'_>>,
    function: &'b Function<'a>,
) -> Option<MwpType<'b, 'a>> {
    let module = match function.return_type.as_ref().map(|ty| &ty.type_annotation) {
        Some(TSType::TSTypeReference(reference)) => {
            let is_mwp = match &reference.type_name {
                TSTypeName::IdentifierReference(id) => id.name == "ModuleWithProviders",
                TSTypeName::QualifiedName(name) => name.right.name == "ModuleWithProviders",
                TSTypeName::ThisExpression(_) => false,
            };
            if !is_mwp {
                return Some(MwpType::Dynamic);
            }
            typed_module(function)?
        }
        _ => match typed_module(function) {
            Some(module) => module,
            None => return Some(MwpType::Dynamic),
        },
    };
    if let TSTypeName::IdentifierReference(id) = module {
        let is_type_param = [function.type_parameters.as_deref(), class_type_params]
            .into_iter()
            .flatten()
            .any(|params| params.params.iter().any(|p| p.name.name == id.name));
        if is_type_param {
            return None;
        }
    }
    Some(MwpType::Module(module))
}

/// The name of the NgModule in the return type of `function`: `T` of a type `X<T>`, which has to
/// be `ModuleWithProviders`, or of an intersection with `{ngModule: T}` or `{ngModule: typeof T}`.
pub(crate) fn typed_module<'b, 'a>(function: &'b Function<'a>) -> Option<&'b TSTypeName<'a>> {
    match &function.return_type.as_ref()?.type_annotation {
        TSType::TSTypeReference(reference) => {
            match reference.type_arguments.as_ref()?.params.as_slice() {
                [TSType::TSTypeReference(module)] => Some(&module.type_name),
                _ => None,
            }
        }
        TSType::TSIntersectionType(ty) => ty
            .types
            .iter()
            .filter_map(|ty| match ty {
                TSType::TSTypeLiteral(literal) => Some(&literal.members),
                _ => None,
            })
            .flatten()
            .find_map(|member| {
                let TSSignature::TSPropertySignature(property) = member else { return None };
                if !property.key.is_specific_static_name("ngModule") {
                    return None;
                }
                match &property.type_annotation.as_ref()?.type_annotation {
                    TSType::TSTypeReference(module) => Some(&module.type_name),
                    TSType::TSTypeQuery(module) => module.expr_name.as_ts_type_name(),
                    _ => None,
                }
            }),
        _ => None,
    }
}

/// What a call gives whose function ngtsc can't run, or whose value is in
/// another file.
pub enum OutsideCall {
    /// A `ModuleWithProviders`. `is_typed` when ngtsc has it from the return
    /// type of the function.
    Module { is_typed: bool },
    /// The function returns a `ModuleWithProviders` without a type argument.
    MissingGeneric {
        function: String,
        /// The type, when it is in this file.
        r#type: Option<Span>,
    },
    /// The function, called `name`, has no body, and returns something else.
    External { name: String },
    /// The function does more than return a value, which it doesn't say is a
    /// `ModuleWithProviders`.
    Complex,
}

/// Whether ngtsc finds an NgModule in the return type of `function`:
/// `ModuleWithProviders`, or an intersection with `{ngModule: M}`.
pub(crate) fn has_module_type(function: &Function<'_>, consts: &StringConsts<'_>) -> bool {
    match function.return_type.as_ref().map(|ty| &ty.type_annotation) {
        Some(TSType::TSTypeReference(reference)) => {
            is_module_with_providers(&reference.type_name, consts)
        }
        Some(TSType::TSIntersectionType(ty)) => ty.types.iter().any(|ty| {
            matches!(ty, TSType::TSTypeLiteral(literal) if literal.members.iter().any(|member| {
                matches!(member, TSSignature::TSPropertySignature(property)
                    if property.key.is_specific_static_name("ngModule"))
            }))
        }),
        _ => false,
    }
}

impl OutsideCall {
    /// What `call` gives, of a function that this file doesn't show or whose
    /// body ngtsc can't read. `modules`: where a `ModuleWithProviders` can be.
    pub(crate) fn read<'a>(
        call: &'a CallExpression<'a>,
        modules: bool,
        consts: &StringConsts<'a>,
    ) -> Option<Self> {
        let names = member_names(&call.callee)?;
        let (first, path) = names.split_first()?;
        if let Some(import) = consts.scope().import(first) {
            let path = match import.imported {
                Some(imported) => std::iter::once(imported).chain(path.iter().copied()).collect(),
                None => path.to_vec(),
            };
            #[cfg(not(feature = "cross_file_elision"))]
            let result = (path, None).1;
            #[cfg(feature = "cross_file_elision")]
            let result = consts.resolver()?.module_call(import.module, &path, modules);
            return result;
        }
        let callee = Evaluator::this_file(consts).evaluate(&call.callee);
        let Value::Reference { name, kind: RefKind::Function(function, _) } = &callee else {
            return None;
        };
        let function = consts.scope().first_declaration(name, function);
        let class = (!path.is_empty()).then_some(*first);
        // The evaluator has the value of a function of this file.
        Self::of(function, class, names.last()?, modules, consts)
            .filter(|call| !matches!(call, Self::Complex))
    }

    /// What a call of `function` gives, `name` or the static method `name` of
    /// `class`, when that is one of these. `modules`: where ngtsc has the
    /// NgModule from the return type.
    pub(crate) fn of(
        function: &Function<'_>,
        class: Option<&str>,
        name: &str,
        modules: bool,
        consts: &StringConsts<'_>,
    ) -> Option<Self> {
        let body = function.body.as_ref();
        // ngtsc evaluates one `return`.
        if let Some(body) = body
            && let [Statement::ReturnStatement(ret)] = body.statements.as_slice()
        {
            return match evaluated(ret.argument.as_ref()?) {
                Expression::ObjectExpression(object) => match object_ng_module(object)? {
                    ObjectModule::Value(_) => Some(Self::Module { is_typed: false }),
                    ObjectModule::Dynamic => None,
                },
                _ => None,
            };
        }
        if modules
            && let Some(return_type) = &function.return_type
            && let TSType::TSTypeReference(reference) = &return_type.type_annotation
            && is_module_with_providers(&reference.type_name, consts)
        {
            return Some(
                if reference.type_arguments.as_ref().is_some_and(|a| a.params.len() == 1) {
                    Self::Module { is_typed: true }
                } else {
                    let class = class.map_or_else(String::new, |class| format!("{class}."));
                    Self::MissingGeneric {
                        function: format!("{class}{name}"),
                        r#type: Some(reference.span),
                    }
                },
            );
        }
        let is_module = modules && has_module_type(function, consts);
        (!is_module).then(|| match body {
            Some(_) => Self::Complex,
            None => Self::External { name: name.into() },
        })
    }

    /// Whether ngtsc has no value for the call.
    pub(crate) fn is_dynamic(&self) -> bool {
        matches!(self, Self::External { .. } | Self::Complex)
    }

    /// The error of the call where `at` must be an array, for which `message`
    /// says so.
    #[cold]
    pub(crate) fn not_an_array(
        &self,
        call: &CallExpression<'_>,
        message: &str,
        at: Span,
    ) -> Option<FatalError> {
        if let Self::Module { is_typed: true } = self {
            // ngtsc has no name for the value it makes up.
            let message = format!("{message} Value is of type 'unknown'.");
            return Some(FatalError::new(ErrorCode::ValueHasWrongType, message, at));
        }
        self.error(call, message, at)
    }

    /// The error of the call where `at` can't have what it gives, for which
    /// `message` says so.
    #[cold]
    pub(crate) fn error(
        &self,
        call: &CallExpression<'_>,
        message: &str,
        at: Span,
    ) -> Option<FatalError> {
        match self {
            Self::Module { .. } => None,
            Self::MissingGeneric { function, r#type } => Some(FatalError::new(
                ErrorCode::NgmoduleModuleWithProvidersMissingGeneric,
                format!(
                    "{function} returns a ModuleWithProviders type without a generic type \
                     argument. Please add a generic type argument to the ModuleWithProviders type. \
                     If this occurrence is in library code you don't control, please contact the \
                     library authors."
                ),
                r#type.unwrap_or(call.span),
            )),
            Self::External { .. } | Self::Complex => {
                let message = format!("{message} Value could not be determined statically.");
                Some(FatalError::new(ErrorCode::ValueHasWrongType, message, at))
            }
        }
    }
}

/// The names of `a.b.c`.
fn member_names<'a>(expr: &'a Expression<'a>) -> Option<Vec<&'a str>> {
    match evaluated(expr) {
        Expression::Identifier(id) => Some(vec![id.name.as_str()]),
        Expression::StaticMemberExpression(member) => {
            let mut names = member_names(&member.object)?;
            names.push(member.property.name.as_str());
            Some(names)
        }
        _ => None,
    }
}

/// Whether `name` is Angular's `ModuleWithProviders`, imported by the file of `consts`.
fn is_module_with_providers(name: &TSTypeName<'_>, consts: &StringConsts<'_>) -> bool {
    let (local, member) = match name {
        TSTypeName::IdentifierReference(id) => (id.name.as_str(), None),
        TSTypeName::QualifiedName(name) => match &name.left {
            TSTypeName::IdentifierReference(namespace) => {
                (namespace.name.as_str(), Some(name.right.name.as_str()))
            }
            _ => return false,
        },
        TSTypeName::ThisExpression(_) => return false,
    };
    consts.scope().import(local).is_some_and(|import| {
        import.module == crate::r3::CORE
            && import.imported.or(member) == Some("ModuleWithProviders")
            && import.imported.is_some() != member.is_some()
    })
}

/// `expr` without what ngtsc's evaluator looks through: parentheses, `as`
/// and `!` (`visitExpression`). It can't evaluate `satisfies`, `<T>x` or
/// `x<T>`.
pub fn evaluated<'b, 'a>(mut expr: &'b Expression<'a>) -> &'b Expression<'a> {
    loop {
        expr = match expr {
            Expression::ParenthesizedExpression(e) => &e.expression,
            Expression::TSAsExpression(e) => &e.expression,
            Expression::TSNonNullExpression(e) => &e.expression,
            _ => return expr,
        };
    }
}

/// `(namespace, class, method)` of a `Class.method(...)` or
/// `ns.Class.method(...)` call.
fn static_call<'b>(
    call: &'b oxc_ast::ast::CallExpression<'_>,
) -> Option<(Option<&'b str>, &'b str, &'b str)> {
    let Expression::StaticMemberExpression(member) = evaluated(&call.callee) else { return None };
    let method = member.property.name.as_str();
    match evaluated(&member.object) {
        Expression::Identifier(class) => Some((None, class.name.as_str(), method)),
        Expression::StaticMemberExpression(class) => {
            let Expression::Identifier(ns) = evaluated(&class.object) else { return None };
            Some((Some(ns.name.as_str()), class.property.name.as_str(), method))
        }
        _ => None,
    }
}

/// What ngtsc reads from a returned object literal.
enum ObjectModule<'b, 'a> {
    /// Its `ngModule` value.
    Value(&'b Expression<'a>),
    /// Nothing: a getter or method makes it give up on the object
    /// (`visitObjectLiteralExpression`).
    Dynamic,
}

/// The `ngModule` of an object literal, `None` when unsure: a spread or
/// computed key could set it, or there is none.
fn object_ng_module<'b, 'a>(
    object: &'b oxc_ast::ast::ObjectExpression<'a>,
) -> Option<ObjectModule<'b, 'a>> {
    let mut value = None;
    for property in &object.properties {
        let property = match property {
            ObjectPropertyKind::ObjectProperty(property) => property,
            ObjectPropertyKind::MethodProperty(_) => return Some(ObjectModule::Dynamic),
            ObjectPropertyKind::SpreadProperty(_) => return None,
        };
        if property.key.is_computed() {
            return None;
        }
        if property.key.static_name().is_some_and(|key| key == "ngModule") {
            value = Some(evaluated(&property.value));
        }
    }
    value.map(ObjectModule::Value)
}

/// How a constant's initializer gives a `ModuleWithProviders`.
#[cfg(feature = "cross_file_elision")]
pub enum MwpInit<'b, 'a> {
    /// `Class.method(...)` or `ns.Class.method(...)`.
    Call { namespace: Option<&'b str>, class: &'b str, method: &'b str },
    /// `{ ngModule: T, ... }`: the `T`.
    Module(&'b Expression<'a>),
}

/// How `init` gives a `ModuleWithProviders`, if it is one of the shapes
/// ngtsc can evaluate to one.
#[cfg(feature = "cross_file_elision")]
pub fn module_with_providers_init<'b, 'a>(init: &'b Expression<'a>) -> Option<MwpInit<'b, 'a>> {
    match evaluated(init) {
        Expression::CallExpression(call) => {
            let (namespace, class, method) = static_call(call)?;
            Some(MwpInit::Call { namespace, class, method })
        }
        Expression::ObjectExpression(object) => match object_ng_module(object)? {
            ObjectModule::Value(value) => Some(MwpInit::Module(value)),
            ObjectModule::Dynamic => None,
        },
        _ => None,
    }
}

/// The initializer of the top-level `const name = ...` of `program`, or the expression of its
/// `export default` for `"default"`.
pub fn top_level_const_init<'b, 'a>(
    program: &'b Program<'a>,
    name: &str,
) -> Option<&'b Expression<'a>> {
    top_level_init(program, name, false).map(|(init, _)| init)
}

/// The initializer of the top-level `const`, `let` or `var` `name` of
/// `program`, and where its declaration starts. ngtsc's evaluator reads
/// the initializer of any variable (`getVariableValue`).
fn top_level_var_init<'b, 'a>(
    program: &'b Program<'a>,
    name: &str,
) -> Option<(&'b Expression<'a>, u32)> {
    top_level_init(program, name, true)
}

fn top_level_init<'b, 'a>(
    program: &'b Program<'a>,
    name: &str,
    any_kind: bool,
) -> Option<(&'b Expression<'a>, u32)> {
    use oxc_ast::ast::VariableDeclarationKind;
    program.body.iter().find_map(|stmt| {
        let declaration = match stmt {
            Statement::ExportDefaultDeclaration(decl) if name == "default" => {
                return Some((decl.declaration.as_expression()?, decl.span.start));
            }
            Statement::ExportDeclaration(decl) => &decl.declaration,
            _ => stmt.as_declaration()?,
        };
        let Declaration::VariableDeclaration(vars) = declaration else { return None };
        let read = match vars.kind {
            VariableDeclarationKind::Const => true,
            VariableDeclarationKind::Let | VariableDeclarationKind::Var => any_kind,
            _ => false,
        };
        if !read {
            return None;
        }
        let var = vars
            .declarations
            .iter()
            .find(|var| var.id.get_binding_identifier().is_some_and(|id| id.name == name))?;
        Some((var.init.as_ref()?, var.span.start))
    })
}

/// The top-level class `program` declares as `name`.
fn top_level_class<'b, 'a>(program: &'b Program<'a>, name: &str) -> Option<&'b Class<'a>> {
    program.body.iter().find_map(|stmt| {
        let class = match stmt {
            Statement::ClassDeclaration(class) => class,
            Statement::ExportDeclaration(decl) => match &decl.declaration {
                Declaration::ClassDeclaration(class) => class,
                _ => return None,
            },
            Statement::ExportDefaultDeclaration(decl) => match &decl.declaration {
                oxc_ast::ast::ExportDefaultDeclarationKind::ClassDeclaration(class) => class,
                _ => return None,
            },
            _ => return None,
        };
        class.id.as_ref().is_some_and(|id| id.name == name).then_some(&**class)
    })
}

/// The function `program` declares at the top level as `name` (the first
/// overload, which ngtsc reads).
pub fn top_level_function<'b, 'a>(
    program: &'b Program<'a>,
    name: &str,
) -> Option<&'b Function<'a>> {
    program.body.iter().find_map(|stmt| {
        let function = match stmt {
            Statement::FunctionDeclaration(function) => function,
            Statement::ExportDeclaration(decl) => match &decl.declaration {
                Declaration::FunctionDeclaration(function) => function,
                _ => return None,
            },
            Statement::ExportDefaultDeclaration(decl) => match &decl.declaration {
                oxc_ast::ast::ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                    function
                }
                _ => return None,
            },
            _ => return None,
        };
        let is_named = match &function.id {
            Some(id) => id.name == name,
            // `export default function () {}`
            None => name == "default",
        };
        is_named.then_some(&**function)
    })
}

/// The name `program` writes the NgModule of `class.method(...)` by, when
/// `class` is declared there.
fn method_module<'b>(program: &'b Program<'_>, class: &str, method: &str) -> Option<&'b str> {
    method_read(program, class, method, 0).known()
}

/// What `class.method(...)` gives, `class` and the methods it calls
/// declared in `program`.
fn method_read<'b>(
    program: &'b Program<'_>,
    class: &str,
    method: &str,
    depth: u8,
) -> MwpRead<&'b str> {
    const MAX_CALLS: u8 = 8;
    let Some(class) = top_level_class(program, class).filter(|_| depth <= MAX_CALLS) else {
        return MwpRead::Unknown;
    };
    let name = |name: &'b TSTypeName<'_>| match name {
        TSTypeName::IdentifierReference(id) => MwpRead::Known(id.name.as_str()),
        _ => MwpRead::Unknown,
    };
    match static_method_ng_module(class, method) {
        Some(MwpModule::Value(Expression::Identifier(id))) => MwpRead::Known(id.name.as_str()),
        Some(MwpModule::Type(type_name)) => name(type_name),
        Some(MwpModule::Dynamic) => MwpRead::Dynamic,
        Some(MwpModule::Call { namespace: None, class, method, fallback }) => {
            match method_read(program, class, method, depth + 1) {
                MwpRead::Dynamic => match fallback {
                    Some(MwpType::Module(type_name)) => name(type_name),
                    Some(MwpType::Dynamic) => MwpRead::Dynamic,
                    None => MwpRead::Unknown,
                },
                read => read,
            }
        }
        _ => MwpRead::Unknown,
    }
}

/// How the transform sees a binding of the compiled file.
pub enum Binding {
    /// A value import the output keeps anyway (`kept`), by name or default.
    Import { kept: bool },
    /// `import * as ns`.
    Namespace,
    /// Anything else: a declaration, a type-only import, nothing.
    Other,
}

/// How the compiled file names a class cross-file analysis found.
#[cfg_attr(not(feature = "cross_file_elision"), expect(dead_code))]
pub enum NamedClass {
    /// A class the file declares, by its name.
    Local(String),
    /// The export `name` of the module `specifier`.
    Module { specifier: String, name: String },
}

/// A question to cross-file analysis about a binding the compiled file
/// imports: what `name` (or `namespace.name`) is, or what `use_` of it gives.
#[cfg_attr(not(feature = "cross_file_elision"), expect(dead_code))]
pub struct Question<'s> {
    pub namespace: Option<&'s str>,
    pub name: &'s str,
    pub r#use: Use<'s>,
}

/// What a list writes of a binding.
#[cfg_attr(not(feature = "cross_file_elision"), expect(dead_code))]
#[derive(Clone, Copy)]
pub enum Use<'s> {
    /// The binding itself.
    Name,
    /// `...name`: only a `const` array counts.
    Spread,
    /// `name.method(...)`.
    Method(&'s str),
    /// `name(...)`.
    Call,
    /// `name.a.b`, a member of an object.
    Member(&'s [&'s str]),
    /// A class of another file, `name` there, that the evaluator found.
    Class(&'s ForeignRef),
}

/// What cross-file analysis read for a [`Question`]. `unready` is set when
/// a class may not be defined yet as the NgModule is: its file, or the one
/// it is imported through, loads this one back.
#[cfg_attr(not(feature = "cross_file_elision"), expect(dead_code))]
pub enum Answer {
    /// A class the file imports by this name: it is listed as written. `class` is what a
    /// declaration file calls it, when the name is a constant with the class (`const X = A`).
    AsWritten { class: Option<NamedClass>, unready: bool },
    /// The classes it gives, a `const` list flattened and each
    /// `ModuleWithProviders` as its NgModule. `forward_ref` is set when
    /// the list writes a `forwardRef`.
    Classes { classes: Vec<NamedClass>, unready: bool, forward_ref: bool },
}

/// Cross-file analysis of a [`Question`]; `None` when it can't tell.
pub type ResolveImported<'r> = &'r dyn Fn(&Question<'_>) -> Option<Answer>;

/// A class a list entry names.
enum Ref {
    /// By a name of the compiled file.
    Local(String),
    /// The export `name` of `specifier`, through a namespace import.
    Module { specifier: String, name: String },
    /// By the name `local` of the compiled file, a constant, here or imported, with the class `name`
    /// of `specifier`.
    Alias { local: String, specifier: String, name: String },
    /// `namespace.name`: another body of the `namespace` around the NgModule
    /// exports it (see `component::merged_namespaces`).
    Namespaced { namespace: String, name: String },
}

/// Where the names in the lists of a nested class are looked up.
#[derive(Clone, Copy)]
pub struct NestedNames<'s> {
    pub scoping: &'s oxc_semantic::Scoping,
    pub source: &'s str,
}

/// A top-level entry of a list.
struct Entry {
    span: Span,
    /// The name the decorator parser lists for it (`extract_reference_array`).
    fallback: Option<String>,
    /// The classes it gives, `None` when unsure.
    refs: Option<Vec<Ref>>,
}

/// A list of an `@NgModule`.
#[derive(Clone, Copy)]
pub enum ListKey {
    Bootstrap,
    Declarations,
    Imports,
    Exports,
}

/// The `bootstrap`, `declarations`, `imports` and `exports` of an `@NgModule`,
/// read like ngtsc's `resolveTypeList`: nested arrays and `const` lists flattened,
/// each `ModuleWithProviders` listed as its NgModule, duplicates kept.
pub struct ModuleLists {
    lists: [Vec<Entry>; 4],
    /// Whether the lists must be read lazily (`() => [...]`): one names a
    /// class of this file declared after the NgModule, or lists an import
    /// by a name written after it (ngtsc's `isExpressionForwardReference`),
    /// or a `forwardRef` target that may not be initialized yet.
    pub wrap: bool,
}

/// How deep `const` lists and nested arrays are followed.
const MAX_DEPTH: u8 = 8;

/// Read the lists of the `@NgModule` `class`. `forward_refs` is whether the
/// parser saw a `forwardRef`: it wrapped every list then, so the wrap stays
/// unless every entry is known to be defined.
///
/// `nested` is given for a class that a function, a block or a namespace
/// declares. An entry that names a binding of it is listed as written then.
pub fn read_module_lists<'a>(
    program: &'a Program<'a>,
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
    forward_refs: bool,
    nested: Option<NestedNames<'_>>,
    binding: impl Fn(&str) -> Binding,
    resolve_imported: Option<ResolveImported<'_>>,
) -> Option<ModuleLists> {
    let config = decorator_args(find_ng_module_decorator(&class.decorators, Some(consts))?).ok()?;
    let mut walker = Walker {
        program,
        module: class,
        consts,
        nested,
        binding,
        resolve_imported,
        wrap: false,
        unsure: false,
        late: false,
    };
    let lists = ["bootstrap", "declarations", "imports", "exports"].map(|key| {
        config
            .and_then(|config| config_property(config, key))
            .map(|value| walker.entries(value))
            .unwrap_or_default()
    });
    let wrap = walker.wrap || (forward_refs && walker.unsure);
    Some(ModuleLists { lists, wrap })
}

impl ModuleLists {
    /// The `key` list, `None` when the names the parser read are all there
    /// is. `written` is the list as written, for the entries that weren't
    /// read and name no class. `namespace_of` gives the namespace import of a
    /// module specifier; it is called in the order the classes are listed.
    pub fn emit<'a>(
        &self,
        allocator: &'a oxc_allocator::Allocator,
        key: ListKey,
        written: Option<&crate::output::ast::OutputExpression<'a>>,
        mut namespace_of: impl FnMut(&str) -> oxc_str::Ident<'a>,
    ) -> Option<oxc_allocator::Vec<'a, crate::output::ast::OutputExpression<'a>>> {
        use crate::output::ast::{OutputAstBuilder, OutputExpression, ReadVarExpr};
        use oxc_allocator::Box;

        let entries = &self.lists[key as usize];
        if entries.iter().all(|entry| entry.refs.is_none() && entry.fallback.is_some()) {
            return None;
        }
        // An entry as written, a spread as the list it spreads: the linker
        // takes no spread there, and the runtime flattens the scope.
        let as_written = |index: usize| {
            let entry = match written? {
                OutputExpression::LiteralArray(list) => list.entries.get(index)?,
                written => written,
            };
            let entry = match entry {
                OutputExpression::SpreadElement(spread) => &*spread.expr,
                entry => entry,
            };
            Some(entry.clone_in(allocator))
        };
        let name = |name: &str| oxc_str::Ident::from(allocator.alloc_str(name));
        let read_var = |name: oxc_str::Ident<'a>| {
            OutputExpression::ReadVar(Box::new_in(
                ReadVarExpr { name, source_span: None },
                &allocator,
            ))
        };
        let mut list = oxc_allocator::Vec::new_in(&allocator);
        for (index, entry) in entries.iter().enumerate() {
            let Some(refs) = &entry.refs else {
                list.extend(match entry.fallback.as_deref() {
                    Some(fallback) => Some(read_var(name(fallback))),
                    None => as_written(index),
                });
                continue;
            };
            for class in refs {
                list.push(match class {
                    Ref::Local(local) | Ref::Alias { local, .. } => read_var(name(local)),
                    Ref::Namespaced { namespace, name: export } => OutputAstBuilder::export_read(
                        allocator,
                        read_var(name(namespace)),
                        name(export),
                    ),
                    // `i1.X`, or `i1["h-dir"]` for an export named by a string.
                    Ref::Module { specifier, name: export } => OutputAstBuilder::export_read(
                        allocator,
                        read_var(namespace_of(specifier)),
                        name(export),
                    ),
                });
            }
        }
        Some(list)
    }

    /// Whether every entry of the `key` list was read.
    pub fn is_complete(&self, key: ListKey) -> bool {
        self.lists[key as usize].iter().all(|entry| entry.refs.is_some())
    }

    /// Where the entries of the `key` list are that weren't read, each with the name of the one
    /// class that it is listed as.
    pub fn unread(&self, key: ListKey) -> impl Iterator<Item = (Span, Option<&str>)> + '_ {
        let entries = self.lists[key as usize].iter();
        entries
            .filter(|entry| entry.refs.is_none())
            .map(|entry| (entry.span, entry.fallback.as_deref()))
    }

    /// The `.d.ts` type reference of each class of the `key` list, read
    /// like `emit`. `type_ref(None, name)` maps a name of this file, and
    /// `type_ref(Some(specifier), name)` an export of a module. An unread
    /// entry maps its parser name. Called in the order the classes are
    /// listed.
    pub fn type_refs(
        &self,
        key: ListKey,
        mut type_ref: impl FnMut(Option<&str>, &str) -> String,
    ) -> std::vec::Vec<String> {
        let mut list = std::vec::Vec::new();
        for entry in &self.lists[key as usize] {
            let Some(refs) = &entry.refs else {
                list.extend(entry.fallback.as_deref().map(|name| type_ref(None, name)));
                continue;
            };
            list.extend(refs.iter().map(|class| match class {
                Ref::Local(name) | Ref::Namespaced { name, .. } => type_ref(None, name),
                Ref::Module { specifier, name } | Ref::Alias { specifier, name, .. } => {
                    type_ref(Some(specifier), name)
                }
            }));
        }
        list
    }
}

/// `(object, name)` of `object.name`, or of `object['name']`, which
/// ngtsc's evaluator reads the same way.
fn member_access<'b, 'a>(expr: &'b Expression<'a>) -> Option<(&'b Expression<'a>, &'b str)> {
    match expr {
        Expression::StaticMemberExpression(member) => {
            Some((&member.object, member.property.name.as_str()))
        }
        Expression::ComputedMemberExpression(member) => match evaluated(&member.expression) {
            Expression::StringLiteral(key) => Some((&member.object, key.value.as_str()?)),
            Expression::TemplateLiteral(key) if key.expressions.is_empty() => {
                Some((&member.object, key.quasis.first()?.value.cooked.as_ref()?.as_str()?))
            }
            _ => None,
        },
        _ => None,
    }
}

/// `root` and the names read off it in `root.a.b`.
fn member_path<'b>(expr: &'b Expression<'_>) -> Option<(&'b str, std::vec::Vec<&'b str>)> {
    let (object, name) = member_access(expr)?;
    let (root, mut path) = match evaluated(object) {
        Expression::Identifier(root) => (root.name.as_str(), std::vec::Vec::new()),
        object => member_path(object)?,
    };
    path.push(name);
    Some((root, path))
}

/// Reads list entries in the compiled file.
struct Walker<'a, 'c, 'r, B> {
    program: &'a Program<'a>,
    module: &'a Class<'a>,
    consts: &'c StringConsts<'a>,
    /// See [`read_module_lists`].
    nested: Option<NestedNames<'c>>,
    binding: B,
    resolve_imported: Option<ResolveImported<'r>>,
    wrap: bool,
    /// Set when an entry is unread, or may not be defined yet. The
    /// decorator parser wraps every list once one writes a `forwardRef`,
    /// so the wrap stays then.
    unsure: bool,
    /// Set while reading the initializer of a variable (or the method of a
    /// class) written after the NgModule. A name ngtsc writes as this file
    /// writes it there comes after the NgModule, so ngtsc wraps the lists
    /// (`isExpressionForwardReference` looks at where the written name
    /// sits).
    late: bool,
}

impl<'a, B: Fn(&str) -> Binding> Walker<'a, '_, '_, B> {
    /// The top-level entries of a list. A value that is not an array
    /// literal (`imports: MODS`) is one entry.
    fn entries(&mut self, value: &'a Expression<'a>) -> std::vec::Vec<Entry> {
        let Expression::ArrayExpression(array) = value else {
            let refs = if self.names_enclosing(value) {
                None
            } else {
                self.spread(value, 0).or_else(|| self.evaluate(value, true))
            };
            self.unsure |= refs.is_none();
            return vec![Entry { span: value.span(), fallback: None, refs }];
        };
        array
            .elements
            .iter()
            .map(|element| {
                let expr = match element {
                    ArrayExpressionElement::SpreadElement(spread) => Some(&spread.argument),
                    _ => element.as_expression(),
                };
                let refs = if let Some(refs) = expr.and_then(|expr| self.nested_calls(expr)) {
                    Some(refs)
                } else if expr.is_some_and(|expr| self.names_enclosing(expr)) {
                    self.unsure = true;
                    self.enclosing_name(element).map(|class| vec![class])
                } else {
                    self.element(element, 0).or_else(|| {
                        let spread = matches!(element, ArrayExpressionElement::SpreadElement(_));
                        self.evaluate(expr?, spread)
                    })
                };
                self.unsure |= refs.is_none();
                let fallback = list_entry(element, Some(self.consts)).name.map(Into::into);
                Entry { span: element.span(), fallback, refs }
            })
            .collect()
    }

    /// The module of the call `X.forRoot(…)`, `ns.X.forRoot(…)` or `mk(…)` in a list of a nested
    /// class, or of each in an array of them, when the file declares or imports what is called. It
    /// is read off the function, so what the call is given can be anything, as for ngtsc: a
    /// parameter of the function around the class.
    fn nested_calls(&mut self, expr: &'a Expression<'a>) -> Option<std::vec::Vec<Ref>> {
        self.nested?;
        let call = match evaluated(expr) {
            Expression::CallExpression(call) => call,
            Expression::ArrayExpression(array) => {
                let mut refs = std::vec::Vec::new();
                for element in &array.elements {
                    refs.extend(self.nested_calls(element.as_expression()?)?);
                }
                return Some(refs);
            }
            _ => return None,
        };
        if self.names_enclosing(&call.callee) {
            return None;
        }
        if let Expression::Identifier(function) = evaluated(&call.callee) {
            return self.function_call(&function.name);
        }
        let (namespace, class, method) = static_call(call)?;
        self.mwp_call(namespace, class, method)
    }

    /// Whether `expr`, in a list of a nested class, names a binding that is not
    /// the file's: one of the function, block or namespace around the class, one
    /// that another body of the namespace exports, or one oxc finds no
    /// declaration for. A name declared after the NgModule, also in a later body
    /// of the namespace, wraps the lists (see [`Self::local_class`]).
    fn names_enclosing(&mut self, expr: &Expression<'a>) -> bool {
        struct Names<'s, 'c> {
            scoping: &'s oxc_semantic::Scoping,
            file: &'s crate::directive::FileScope<'c>,
            module: Span,
            found: bool,
            late: bool,
        }
        impl<'a> Visit<'a> for Names<'_, '_> {
            fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
                let scoping = self.scoping;
                let symbol = it
                    .reference_id
                    .get()
                    .and_then(|reference| scoping.get_reference(reference).symbol_id());
                if let Some(symbol) = symbol
                    && scoping.symbol_scope_id(symbol) != scoping.root_scope_id()
                {
                    self.found = true;
                    self.late |= scoping.symbol_span(symbol).start > self.module.start;
                    return;
                }
                let declaration = self.file.declaration_around(self.module, &it.name);
                self.found |= symbol.is_none() || declaration.is_some();
                self.late |= declaration.is_some_and(|span| span.start > self.module.start);
            }
        }
        let Some(NestedNames { scoping, .. }) = self.nested else { return false };
        let mut names = Names {
            scoping,
            file: self.consts.scope(),
            module: self.module.span,
            found: false,
            late: false,
        };
        names.visit_expression(expr);
        self.wrap |= names.late;
        names.found
    }

    /// `X` for the entry `X` or `forwardRef(() => X)` of a nested class.
    fn enclosing_name(&self, element: &'a ArrayExpressionElement<'a>) -> Option<Ref> {
        let id = match element {
            ArrayExpressionElement::Identifier(id) => id,
            _ => match try_unwrap_forward_ref(element.as_expression()?, Some(self.consts))? {
                Expression::Identifier(id) => id,
                _ => return None,
            },
        };
        let name = id.name.to_string();
        let namespace = self.nested.and_then(|NestedNames { source, .. }| {
            crate::component::signal_debug_name::namespace_of_read(source, id.span)
        });
        Some(match namespace {
            Some(namespace) => Ref::Namespaced { namespace, name },
            None => Ref::Local(name),
        })
    }

    /// The classes of the value ngtsc's evaluator gives for `expr`, for what
    /// is not read by its shape: a member of an object, the result of a
    /// function... Only an array counts for a `spread`.
    ///
    /// An import is asked about by its name where the value holds it, which
    /// also reads what only a type tells (the `ModuleWithProviders` of a
    /// package). The other files are evaluated when the value depends on one.
    fn evaluate(&mut self, expr: &'a Expression<'a>, spread: bool) -> Option<std::vec::Vec<Ref>> {
        [Evaluator::this_file(self.consts), Evaluator::with_forward_refs(self.consts)]
            .map(Evaluator::reads_modules)
            .iter()
            .find_map(|evaluator| {
                let value = evaluator.evaluate(expr);
                if spread && !matches!(value, Value::Array(_)) {
                    return None;
                }
                let mut refs = std::vec::Vec::new();
                self.value_refs(&value, &mut refs)?;
                Some(refs)
            })
    }

    fn value_refs(&mut self, value: &Value<'a>, refs: &mut std::vec::Vec<Ref>) -> Option<()> {
        let mut rest = vec![value];
        while let Some(value) = rest.pop() {
            match value {
                Value::Reference { kind: RefKind::TypedModule(Some(module)), .. } => {
                    rest.push(module);
                }
                Value::Array(items) => rest.extend(items.iter().rev()),
                Value::Object(_) => rest.push(&value.prop("ngModule")?.value),
                Value::Reference { name, kind: RefKind::Class(_) } => {
                    refs.extend(self.class_name(name)?);
                }
                Value::Reference {
                    name,
                    kind: RefKind::Import { local, namespace, target, .. },
                } => {
                    refs.extend(match (namespace, local, target) {
                        (Some(namespace), ..) => self.ask_namespace(namespace, name, Use::Name)?,
                        (None, Some(local), _) => self.ask_import(local, Use::Name)?,
                        (None, None, Some(target)) => {
                            let answer = self.ask(&Question {
                                namespace: None,
                                name,
                                r#use: Use::Class(target),
                            })?;
                            self.classes(answer)?
                        }
                        (None, None, None) => return None,
                    });
                }
                Value::Forward(target) => {
                    self.in_forward_ref(|this| this.value_refs(target, refs))?
                }
                _ => return None,
            }
        }
        Some(())
    }

    fn element(
        &mut self,
        element: &'a ArrayExpressionElement<'a>,
        depth: u8,
    ) -> Option<std::vec::Vec<Ref>> {
        match element {
            ArrayExpressionElement::SpreadElement(spread) => self.spread(&spread.argument, depth),
            ArrayExpressionElement::Elision(_) => None,
            _ => self.value(element.to_expression(), depth),
        }
    }

    /// Every element of `array` must resolve. All are read, so a later
    /// class is seen in each.
    fn array(
        &mut self,
        array: &'a oxc_ast::ast::ArrayExpression<'a>,
        depth: u8,
    ) -> Option<std::vec::Vec<Ref>> {
        let mut refs = Some(std::vec::Vec::new());
        for element in &array.elements {
            match (self.element(element, depth + 1), &mut refs) {
                (Some(read), Some(refs)) => refs.extend(read),
                _ => refs = None,
            }
        }
        refs
    }

    /// The operand a `test ? a : b`, `a && b` or `a || b` gives, when its test
    /// can be evaluated. `Err(())` when it can't, `Ok(None)` for another
    /// expression.
    fn chosen(&self, expr: &'a Expression<'a>) -> Result<Option<&'a Expression<'a>>, ()> {
        let truthy = |test: &'a Expression<'a>| {
            Evaluator::new(self.consts).evaluate(test).known_truthy().ok_or(())
        };
        Ok(match expr {
            Expression::ConditionalExpression(e) => {
                Some(if truthy(&e.test)? { &e.consequent } else { &e.alternate })
            }
            Expression::LogicalExpression(e) => Some(match (e.operator, truthy(&e.left)?) {
                (LogicalOperator::And, true) | (LogicalOperator::Or, false) => &e.right,
                (LogicalOperator::And | LogicalOperator::Or, _) => &e.left,
                (LogicalOperator::Coalesce, _) => return Err(()),
            }),
            _ => None,
        })
    }

    /// `...expr`: an array literal, a `const` array, or what gives one.
    fn spread(&mut self, expr: &'a Expression<'a>, depth: u8) -> Option<std::vec::Vec<Ref>> {
        if depth > MAX_DEPTH {
            return None;
        }
        let expr = evaluated(expr);
        if let Some(chosen) = self.chosen(expr).ok()? {
            return self.spread(chosen, depth + 1);
        }
        match expr {
            Expression::ArrayExpression(array) => self.array(array, depth),
            Expression::Identifier(id) => match top_level_var_init(self.program, &id.name) {
                Some((init, start)) => self.read_at(start, |this| this.spread(init, depth + 1)),
                None => self.ask_import(&id.name, Use::Spread),
            },
            Expression::CallExpression(call) => self.array_method(call, depth),
            expr => self.member(expr, true),
        }
    }

    fn value(&mut self, expr: &'a Expression<'a>, depth: u8) -> Option<std::vec::Vec<Ref>> {
        if depth > MAX_DEPTH {
            return None;
        }
        let expr = evaluated(expr);
        if let Some(chosen) = self.chosen(expr).ok()? {
            return self.value(chosen, depth + 1);
        }
        match expr {
            Expression::ArrayExpression(array) => self.array(array, depth),
            Expression::Identifier(id) => self.name(&id.name, depth),
            Expression::CallExpression(call) => {
                if let Some(target) = try_unwrap_forward_ref(expr, Some(self.consts)) {
                    return self.forward_ref(target, depth);
                }
                if let Expression::Identifier(function) = evaluated(&call.callee) {
                    return self.function_call(&function.name);
                }
                if let Some(refs) = self.array_method(call, depth) {
                    return Some(refs);
                }
                let (namespace, class, method) = static_call(call)?;
                self.mwp_call(namespace, class, method)
            }
            Expression::ObjectExpression(object) => match object_ng_module(object)? {
                ObjectModule::Value(Expression::Identifier(id)) => self.class_name(&id.name),
                _ => None,
            },
            expr => self.member(expr, false),
        }
    }

    /// `ns.X`, or a member of an object another file declares. (One this
    /// file declares is left to [`Self::evaluate`].)
    fn member(&mut self, expr: &'a Expression<'a>, spread: bool) -> Option<std::vec::Vec<Ref>> {
        let (root, path) = member_path(expr)?;
        match ((self.binding)(root), path.as_slice()) {
            (Binding::Namespace, [name]) => {
                self.ask_namespace(root, name, if spread { Use::Spread } else { Use::Name })
            }
            (Binding::Namespace, [name, path @ ..]) => {
                self.ask_namespace(root, name, Use::Member(path))
            }
            (Binding::Import { .. }, path) => self.ask_import(root, Use::Member(path)),
            _ => None,
        }
    }

    /// `list.concat(...)` or `list.slice()`, the array methods ngtsc's
    /// evaluator knows.
    fn array_method(
        &mut self,
        call: &'a CallExpression<'a>,
        depth: u8,
    ) -> Option<std::vec::Vec<Ref>> {
        let Expression::StaticMemberExpression(member) = evaluated(&call.callee) else {
            return None;
        };
        match member.property.name.as_str() {
            "slice" if call.arguments.is_empty() => self.spread(&member.object, depth + 1),
            "concat" => {
                let mut refs = self.spread(&member.object, depth + 1)?;
                for argument in &call.arguments {
                    refs.extend(self.value(argument.as_expression()?, depth + 1)?);
                }
                Some(refs)
            }
            _ => None,
        }
    }

    /// A name: a class, a `const` (a list, an alias, a
    /// `ModuleWithProviders`), or an import.
    fn name(&mut self, name: &str, depth: u8) -> Option<std::vec::Vec<Ref>> {
        if depth > MAX_DEPTH {
            return None;
        }
        if self.local_class(name) {
            return Some(vec![Ref::Local(name.into())]);
        }
        let Some((init, start)) = top_level_var_init(self.program, name) else {
            return self.ask_import(name, Use::Name);
        };
        let mut refs = self.read_at(start, |this| this.value(init, depth + 1))?;
        // `const X = ns.A`: ngtsc has this file's own name of the class.
        if let [Ref::Module { specifier, name: class }] = refs.as_mut_slice()
            && start < self.module.span.start
            && self.consts.reads_imports()
            && let Value::Reference { .. } =
                Evaluator::with_forward_refs(self.consts).evaluate(init)
        {
            let (specifier, class) = (std::mem::take(specifier), std::mem::take(class));
            refs = vec![Ref::Alias { local: name.into(), specifier, name: class }];
        }
        Some(refs)
    }

    /// Run `read` with [`Self::late`] set by whether `start`, where what it
    /// reads is written, comes after the NgModule.
    fn read_at<T>(&mut self, start: u32, read: impl FnOnce(&mut Self) -> T) -> T {
        let late = std::mem::replace(&mut self.late, start > self.module.span.start);
        let result = read(self);
        self.late = late;
        result
    }

    /// `class.method(...)` or `namespace.class.method(...)`.
    fn mwp_call(
        &mut self,
        namespace: Option<&str>,
        class: &str,
        method: &str,
    ) -> Option<std::vec::Vec<Ref>> {
        let program = self.program;
        if let Some(namespace) = namespace {
            return self.ask_namespace(namespace, class, Use::Method(method));
        }
        if let Some(declared) = top_level_class(program, class) {
            // The NgModule is named in the method, where the class is.
            let module = method_module(program, class, method)?;
            return self.read_at(declared.span.start, |this| this.class_name(module));
        }
        match (self.binding)(class) {
            Binding::Import { .. } => self.ask_import(class, Use::Method(method)),
            // `ns.function()`
            Binding::Namespace => self.ask_namespace(class, method, Use::Call),
            Binding::Other => None,
        }
    }

    /// `name(...)`: the NgModule of the `ModuleWithProviders` the function
    /// gives, read like a static method's.
    fn function_call(&mut self, name: &str) -> Option<std::vec::Vec<Ref>> {
        let program = self.program;
        let Some(function) = top_level_function(program, name) else {
            return self.ask_import(name, Use::Call);
        };
        let module = match function_ng_module(function)? {
            MwpModule::Value(Expression::Identifier(id))
            | MwpModule::Type(TSTypeName::IdentifierReference(id)) => id.name.as_str(),
            MwpModule::Call { namespace, class, method, .. } => {
                return self
                    .read_at(function.span.start, |this| this.mwp_call(namespace, class, method));
            }
            _ => return None,
        };
        self.read_at(function.span.start, |this| this.class_name(module))
    }

    /// `forwardRef(() => target)`: `target`, read like any entry (ngtsc's
    /// `createForwardRefResolver`). ngtsc wraps the lists only when a name
    /// it writes sits after the NgModule (see `Walker::local_class` and
    /// `Walker::late`). Oxc also keeps the wrap
    /// when the target is unread, or may not be defined yet as the NgModule
    /// is (its file loads this one back): the full-mode scope runs with no
    /// `ngJitMode` guard, so reading it early would throw.
    fn forward_ref(&mut self, target: &'a Expression<'a>, depth: u8) -> Option<std::vec::Vec<Ref>> {
        self.in_forward_ref(|this| this.value(target, depth + 1))
    }

    /// Reads the target of a `forwardRef` (see [`Self::forward_ref`]).
    fn in_forward_ref<T>(&mut self, read: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        let unsure = std::mem::replace(&mut self.unsure, false);
        let refs = read(self);
        self.wrap |= refs.is_none() || self.unsure;
        self.unsure |= unsure;
        refs
    }

    /// A name this file imports.
    fn ask_import(&mut self, name: &str, r#use: Use<'_>) -> Option<std::vec::Vec<Ref>> {
        let Binding::Import { kept } = (self.binding)(name) else { return None };
        match self.ask(&Question { namespace: None, name, r#use })? {
            Answer::AsWritten { class, unready } => {
                self.unsure |= unready;
                let listed = kept && matches!(r#use, Use::Name);
                // Listed by the name written here; see `Walker::late`.
                self.wrap |= listed && self.late;
                let local = name.to_string();
                listed.then(|| {
                    vec![match class {
                        Some(NamedClass::Module { specifier, name }) => {
                            Ref::Alias { local, specifier, name }
                        }
                        Some(NamedClass::Local(_)) | None => Ref::Local(local),
                    }]
                })
            }
            answer @ Answer::Classes { .. } => self.classes(answer),
        }
    }

    /// `r#use` of `namespace.name`.
    fn ask_namespace(
        &mut self,
        namespace: &str,
        name: &str,
        r#use: Use<'_>,
    ) -> Option<std::vec::Vec<Ref>> {
        if !matches!((self.binding)(namespace), Binding::Namespace) {
            return None;
        }
        let answer = self.ask(&Question { namespace: Some(namespace), name, r#use })?;
        self.classes(answer)
    }

    fn ask(&self, question: &Question<'_>) -> Option<Answer> {
        (self.resolve_imported?)(question)
    }

    fn classes(&mut self, answer: Answer) -> Option<std::vec::Vec<Ref>> {
        let Answer::Classes { classes, unready, forward_ref } = answer else { return None };
        // A `forwardRef` in the list asks for the wrap; see `Walker::unsure`
        // for the others.
        self.wrap |= forward_ref && unready;
        self.unsure |= unready;
        classes
            .into_iter()
            .map(|class| match class {
                NamedClass::Local(name) => self.local_class(&name).then_some(Ref::Local(name)),
                NamedClass::Module { specifier, name } => Some(Ref::Module { specifier, name }),
            })
            .collect()
    }

    /// A class this file declares or a kept import, listed by `name`.
    fn class_name(&mut self, name: &str) -> Option<std::vec::Vec<Ref>> {
        if self.local_class(name) {
            return Some(vec![Ref::Local(name.into())]);
        }
        if !matches!((self.binding)(name), Binding::Import { kept: true }) {
            return None;
        }
        if let Some(refs) = self.ask_import(name, Use::Name) {
            return Some(refs);
        }
        // Listed by the name written here; see `Walker::late`.
        self.wrap |= self.late;
        Some(vec![Ref::Local(name.into())])
    }

    /// Whether `name` is a top-level class of this file. One declared after
    /// the NgModule isn't initialized when its definition is: the lists
    /// are wrapped then, like ngtsc does.
    fn local_class(&mut self, name: &str) -> bool {
        let Some(class) = top_level_class(self.program, name) else { return false };
        if class.span.start > self.module.span.start {
            self.wrap = true;
        }
        true
    }
}
