//! Reads of a name that another body of a merged namespace exports.
//!
//! ```ts
//! namespace NS { export class Svc {} }
//! namespace NS { @Directive() export class D { constructor(s: Svc) {} } }
//! ```
//!
//! Each body becomes a function of its own, so TypeScript prints such a read
//! as a member of the namespace: `NS.Svc`. So does the output, in the code of
//! the file as in the definitions the compiler adds: oxc's transformer, which
//! may lower the namespaces later, leaves the name unbound.

use oxc_ast::ast::{
    AssignmentTarget, AssignmentTargetPropertyIdentifier, Class, Declaration, Expression,
    IdentifierName, IdentifierReference, ObjectProperty, Program, SimpleAssignmentTarget,
    Statement, TSModuleReference, TSNamespaceDeclaration, TSNamespaceDeclarationBody,
};
use oxc_ast::builder::AstBuilder;
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_semantic::Scoping;
use oxc_syntax::scope::ScopeId;
use rustc_hash::{FxHashMap, FxHashSet};

use super::signal_debug_name::SignalDebugNames;
use crate::util::DeclaredClass;

/// The value exports of a namespace, by the body each is in.
#[derive(Default)]
struct Namespace<'a> {
    name: &'a str,
    bodies: Vec<(ScopeId, FxHashSet<&'a str>)>,
}

/// The namespaces of a file by their dotted path.
#[derive(Default)]
struct Namespaces<'a> {
    by_path: FxHashMap<String, Namespace<'a>>,
    /// The path of the namespace whose body a scope is.
    paths: FxHashMap<ScopeId, String>,
}

impl<'a> Namespaces<'a> {
    fn collect(program: &Program<'a>) -> Self {
        let mut namespaces = Self::default();
        namespaces.statements(&program.body, "");
        namespaces
    }

    fn statements(&mut self, statements: &[Statement<'a>], parent: &str) {
        for statement in statements {
            match statement {
                Statement::TSNamespaceDeclaration(namespace) => self.namespace(namespace, parent),
                Statement::ExportDeclaration(export) => {
                    if let Declaration::TSNamespaceDeclaration(namespace) = &export.declaration {
                        self.namespace(namespace, parent);
                    }
                }
                _ => {}
            }
        }
    }

    fn namespace(&mut self, declaration: &TSNamespaceDeclaration<'a>, parent: &str) {
        let Some(scope) = declaration.scope_id.get() else { return };
        let name = declaration.id.name.as_str();
        let path = if parent.is_empty() { name.to_string() } else { format!("{parent}.{name}") };
        let exports = match &declaration.body {
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
                self.namespace(inner, &path);
                FxHashSet::from_iter([inner.id.name.as_str()])
            }
            TSNamespaceDeclarationBody::TSModuleBlock(block) => {
                self.statements(&block.body, &path);
                let assigned = block.body.iter().filter_map(|it| assigned_export(it, name));
                block.body.iter().flat_map(exported_values).chain(assigned).collect()
            }
        };
        let namespace = self.by_path.entry(path.clone()).or_default();
        namespace.name = name;
        namespace.bodies.push((scope, exports));
        self.paths.insert(scope, path);
    }

    /// The namespace to read `name` from in the body `scope`, when only
    /// another body exports it.
    fn exported_elsewhere(&self, scope: ScopeId, name: &str) -> Option<&'a str> {
        let namespace = self.by_path.get(self.paths.get(&scope)?)?;
        let mut others = namespace.bodies.iter().filter(|(body, _)| *body != scope);
        others.any(|(_, exports)| exports.contains(name)).then_some(namespace.name)
    }
}

/// The names with a value that `statement` of a namespace body exports.
fn exported_values<'a>(statement: &Statement<'a>) -> Vec<&'a str> {
    let declaration = match statement {
        Statement::ExportDeclaration(export) => &export.declaration,
        _ => return Vec::new(),
    };
    match declaration {
        Declaration::VariableDeclaration(variables) => variables
            .declarations
            .iter()
            .flat_map(|variable| variable.id.get_binding_identifiers())
            .map(|id| id.name.as_str())
            .collect(),
        Declaration::FunctionDeclaration(function) => {
            function.id.iter().map(|id| id.name.as_str()).collect()
        }
        Declaration::ClassDeclaration(class) => {
            class.id.iter().map(|id| id.name.as_str()).collect()
        }
        Declaration::TSEnumDeclaration(it) => vec![it.id.name.as_str()],
        Declaration::TSNamespaceDeclaration(it) => vec![it.id.name.as_str()],
        Declaration::TSImportEqualsDeclaration(it)
            if !matches!(it.module_reference, TSModuleReference::ExternalModuleReference(_)) =>
        {
            vec![it.id.name.as_str()]
        }
        _ => Vec::new(),
    }
}

/// The namespace each read of a name that only another body of it exports goes
/// through.
struct Resolver<'s, 'a> {
    namespaces: Namespaces<'a>,
    scoping: &'s Scoping,
}

impl<'s, 'a> Resolver<'s, 'a> {
    /// `None` when no namespace of the file has two bodies.
    fn new(program: &Program<'a>, scoping: &'s Scoping) -> Option<Self> {
        let namespaces = Namespaces::collect(program);
        let merged = namespaces.by_path.values().any(|namespace| namespace.bodies.len() > 1);
        merged.then_some(Self { namespaces, scoping })
    }

    /// The namespace TypeScript reads `it` from, when it isn't bound where
    /// it's read. `in_type`: `it` is in a type.
    fn namespace_of(&self, it: &IdentifierReference<'a>, in_type: bool) -> Option<&'a str> {
        let reference = self.scoping.get_reference(it.reference_id.get()?);
        if in_type != reference.is_type() {
            return None;
        }
        let from = reference.scope_id();
        for scope in self.scoping.scope_ancestors(from) {
            if let Some(symbol) = self.scoping.get_binding(scope, it.name)
                && self.scoping.symbol_flags(symbol).is_value()
            {
                return None;
            }
            if let Some(namespace) = self.namespaces.exported_elsewhere(scope, &it.name) {
                // Unless its name means something else there.
                let ancestors = self.scoping.scope_ancestors(from);
                return ancestors
                    .take_while(|&id| id != scope)
                    .chain([scope])
                    .all(|id| self.scoping.get_binding(id, namespace.into()).is_none())
                    .then_some(namespace);
            }
        }
        None
    }
}

/// `Svc` in `NS.Svc = Svc;`, as the JIT output exports a decorated class of
/// `namespace`.
fn assigned_export<'a>(statement: &Statement<'a>, namespace: &str) -> Option<&'a str> {
    let Statement::ExpressionStatement(statement) = statement else { return None };
    let Expression::AssignmentExpression(assignment) = &statement.expression else { return None };
    let AssignmentTarget::StaticMemberExpression(member) = &assignment.left else { return None };
    let Expression::Identifier(value) = &assignment.right else { return None };
    let exported = member.property.name == value.name
        && matches!(&member.object, Expression::Identifier(id) if id.name == namespace);
    exported.then(|| value.name.as_str())
}

/// Adds the reads of names another body of a namespace exports, when one of
/// the file's classes is in a namespace.
pub(super) fn add_namespaced_reads<'a>(
    program: &Program<'a>,
    declared: &[DeclaredClass<'_, 'a>],
    scoping: &Scoping,
    names: &mut SignalDebugNames,
) {
    let in_namespace = |class: &Class<'_>| {
        class.scope_id.get().is_some_and(|id| {
            scoping.scope_ancestors(id).any(|id| scoping.scope_flags(id).is_ts_module_block())
        })
    };
    if !declared.iter().any(|site| site.nested && in_namespace(site.class)) {
        return;
    }
    let Some(resolver) = Resolver::new(program, scoping) else { return };
    let mut reads = Reads { resolver, names, in_type: false };
    reads.visit_program(program);
    // The types that name the DI tokens.
    reads.in_type = true;
    for site in declared.iter().filter(|site| site.nested) {
        let Some(constructor) = crate::util::find_constructor(site.class) else { continue };
        for param in crate::util::ctor_params(&constructor.value.params) {
            if let Some(annotation) = param.type_annotation {
                reads.visit_ts_type_annotation(annotation);
            }
        }
    }
}

struct Reads<'r, 's, 'a> {
    resolver: Resolver<'s, 'a>,
    names: &'r mut SignalDebugNames,
    in_type: bool,
}

impl<'a> Visit<'a> for Reads<'_, '_, 'a> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if let Some(namespace) = self.resolver.namespace_of(it, self.in_type) {
            let text = (!self.in_type).then(|| format!("{namespace}.{}", it.name));
            self.names.add_namespaced_read(it.span, namespace, text);
        }
    }

    // `{Svc}` has to name the property.
    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        if it.shorthand
            && let Expression::Identifier(id) = &it.value
        {
            self.shorthand(id);
        } else {
            walk::walk_object_property(self, it);
        }
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        it: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.shorthand(&it.binding);
        if let Some(init) = &it.init {
            self.visit_expression(init);
        }
    }
}

impl<'a> Reads<'_, '_, 'a> {
    fn shorthand(&mut self, id: &IdentifierReference<'a>) {
        if let Some(namespace) = self.resolver.namespace_of(id, false) {
            let text = format!("{0}: {namespace}.{0}", id.name);
            self.names.add_namespaced_read(id.span, namespace, Some(text));
        }
    }
}

/// Reads the names another body of a namespace exports through it, in
/// `program`: oxc's transformer lowers each body without the others. Whether
/// anything changed.
pub(super) fn read_through_namespaces<'a>(
    program: &mut Program<'a>,
    scoping: &Scoping,
    ast: AstBuilder<'a>,
) -> bool {
    let Some(resolver) = Resolver::new(program, scoping) else { return false };
    let mut rewriter = Rewriter { resolver, ast, changed: false };
    rewriter.visit_program(program);
    rewriter.changed
}

struct Rewriter<'s, 'a> {
    resolver: Resolver<'s, 'a>,
    ast: AstBuilder<'a>,
    changed: bool,
}

impl<'a> Rewriter<'_, 'a> {
    /// `NS` and the property `Svc` for a read of `Svc`.
    fn member(
        &mut self,
        id: &IdentifierReference<'a>,
    ) -> Option<(Expression<'a>, IdentifierName<'a>)> {
        let namespace = self.resolver.namespace_of(id, false)?;
        self.changed = true;
        Some((
            Expression::new_identifier(id.span, namespace, &self.ast),
            IdentifierName::new(id.span, id.name, &self.ast),
        ))
    }
}

impl<'a> VisitMut<'a> for Rewriter<'_, 'a> {
    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        if let Expression::Identifier(id) = it {
            if let Some((namespace, name)) = self.member(id) {
                *it = Expression::new_static_member_expression(
                    id.span, namespace, name, false, &self.ast,
                );
            }
        } else {
            walk_mut::walk_expression(self, it);
        }
    }

    fn visit_simple_assignment_target(&mut self, it: &mut SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = it {
            if let Some((namespace, name)) = self.member(id) {
                *it = SimpleAssignmentTarget::new_static_member_expression(
                    id.span, namespace, name, false, &self.ast,
                );
            }
        } else {
            walk_mut::walk_simple_assignment_target(self, it);
        }
    }

    // `{Svc}` has to name the property.
    fn visit_object_property(&mut self, it: &mut ObjectProperty<'a>) {
        walk_mut::walk_object_property(self, it);
        it.shorthand &= matches!(it.value, Expression::Identifier(_));
    }
}
