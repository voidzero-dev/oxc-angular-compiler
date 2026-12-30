//! `forwardRef(() => [A, B])` in the `imports` of a component.
//!
//! ngtsc reads through the `forwardRef` and has the classes of the list
//! (`validateAndFlattenComponentImports`). `ɵɵgetComponentDepsFactory` flattens `imports` first, and
//! only then resolves each entry (`computeStandaloneComponentScope` of `@angular/core`), so it takes
//! the list for a class, and the component has no dependencies.

#[cfg(feature = "cross_file_elision")]
use oxc_ast::ast::{ArrayExpressionElement, BindingPattern, Declaration, Program, Statement};
use oxc_ast::ast::{CallExpression, Expression, MemberExpression, SpreadElement, TSType};
use oxc_ast_visit::{Visit, walk};
#[cfg(feature = "cross_file_elision")]
use oxc_diagnostics::OxcDiagnostic;
#[cfg(feature = "cross_file_elision")]
use oxc_span::GetSpan;
use rustc_hash::FxHashSet;

use crate::directive::{Evaluator, RefKind, StringConsts, Value, forward_ref_target, member_path};
#[cfg(feature = "cross_file_elision")]
use crate::ng_module::module_with_providers::top_level_const_init;

/// More of them around each other are a circle: `const LIST = [forwardRef(() => LIST)]`.
const LIMIT: u8 = 16;

/// How many `forwardRef`s around each other have a list in them, or what may be one since it can't
/// be read, in `imports` and in what it names.
pub(super) fn forwarded_lists<'a>(imports: &Expression<'a>, consts: &StringConsts<'a>) -> u8 {
    if !consts.reads_imports() && !consts.scope().imports_from_core("forwardRef") {
        return 0;
    }
    let mut lists = Lists::new(consts);
    lists.visit_expression(imports);
    lists.read_named()
}

/// [`forwarded_lists`] of the `member` of a class `name` of the file, or of the function `name`.
#[cfg(feature = "cross_file_elision")]
pub(super) fn forwarded_lists_of<'a>(
    name: &str,
    member: Option<&str>,
    consts: &StringConsts<'a>,
) -> u8 {
    let mut lists = Lists::new(consts);
    consts.scope().visit_declaration(name, member, &mut lists);
    lists.read_named()
}

/// Warnings for the lists that `program` exports under a name like that of a class: a component of
/// another file doesn't read them (see [`is_list_name`]), and has none of their classes. A list in a
/// `forwardRef` where `has_class` finds no class that a component can import is one of something
/// else, such as providers, and what can't be read may be one class, which the runtime resolves. The
/// name of a default export is up to the files that import it, so it has no warning.
#[cfg(feature = "cross_file_elision")]
pub(super) fn unread_list_warnings<'a>(
    program: &'a Program<'a>,
    consts: &StringConsts<'a>,
    has_class: impl Fn(&Value<'a>) -> bool,
) -> std::vec::Vec<OxcDiagnostic> {
    if !consts.scope().imports_from_core("forwardRef") {
        return std::vec::Vec::new();
    }
    let mut exported = std::vec::Vec::new();
    for statement in &program.body {
        match statement {
            Statement::ExportDeclaration(export) => {
                let Declaration::VariableDeclaration(variables) = &export.declaration else {
                    continue;
                };
                for variable in &variables.declarations {
                    if let BindingPattern::BindingIdentifier(id) = &variable.id {
                        exported.push((id.name.as_str(), id.span, variable.init.as_ref()));
                    }
                }
            }
            Statement::ExportNamedDeclaration(export) => {
                for specifier in &export.specifiers {
                    let init = top_level_const_init(program, specifier.local.name().as_str());
                    let name = &specifier.exported;
                    exported.push((name.name().as_str(), name.span(), init));
                }
            }
            _ => {}
        }
    }
    exported
        .into_iter()
        .filter_map(|(name, span, init)| {
            let init = init?;
            let is_unread =
                !is_list_name(name) && has_forwarded_list(program, init, consts, &has_class);
            is_unread.then(|| {
                OxcDiagnostic::warn(format!(
                    "A component that has '{name}' of another file in its 'imports' gets none of \
                     its classes, since they are in a list with a 'forwardRef' around it."
                ))
                .with_help(format!(
                    "Write the 'forwardRef' around each class, or give the list a name like \
                     '{name}Imports'."
                ))
                .with_label(span)
            })
        })
        .collect()
}

/// Whether `init`, the value of a constant of `program`, has a list with a class for `has_class` in a
/// `forwardRef`, by itself or in a list.
#[cfg(feature = "cross_file_elision")]
fn has_forwarded_list<'a>(
    program: &'a Program<'a>,
    init: &'a Expression<'a>,
    consts: &StringConsts<'a>,
    has_class: impl Fn(&Value<'a>) -> bool,
) -> bool {
    let evaluator = Evaluator::with_forward_refs(consts);
    // Constants can nest lists deeper than any stack.
    let mut rest = std::vec![init];
    let mut seen = FxHashSet::default();
    while let Some(expr) = rest.pop() {
        match expr.get_inner_expression() {
            Expression::ArrayExpression(array) => {
                rest.extend(array.elements.iter().filter_map(|element| match element {
                    ArrayExpressionElement::SpreadElement(spread) => Some(&spread.argument),
                    _ => element.as_expression(),
                }));
            }
            Expression::Identifier(id) if seen.insert(id.name) => {
                rest.extend(top_level_const_init(program, id.name.as_str()));
            }
            Expression::CallExpression(call) => {
                let list = forward_ref_target(call, consts).map(|it| evaluator.evaluate(it));
                if list.is_some_and(|it| matches!(it, Value::Array(_)) && has_class(&it)) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// A variable or function `name` of the file, or the `member` of a class.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Named<'a> {
    name: &'a str,
    member: Option<&'a str>,
    /// See [`Lists::around`].
    around: u8,
    /// See [`Lists::is_list`].
    is_list: bool,
}

struct Lists<'c, 'a> {
    consts: &'c StringConsts<'a>,
    /// One for all, so that no value is evaluated again.
    evaluator: Evaluator<'c, 'a>,
    /// What is still to be read: constants can nest lists deeper than any stack.
    rest: std::vec::Vec<Named<'a>>,
    /// All that was in [`Self::rest`].
    seen: FxHashSet<Named<'a>>,
    /// How many `forwardRef`s with a list are around what is read.
    around: u8,
    found: u8,
    /// Whether the expression that is read next can't be one class, by its place.
    is_list: bool,
}

impl<'c, 'a> Lists<'c, 'a> {
    fn new(consts: &'c StringConsts<'a>) -> Self {
        Self {
            consts,
            evaluator: Evaluator::with_forward_refs(consts),
            rest: std::vec::Vec::new(),
            seen: FxHashSet::default(),
            around: 0,
            found: 0,
            is_list: true,
        }
    }

    /// Reads what the names that were found stand for. The result is what [`forwarded_lists`] has.
    fn read_named(mut self) -> u8 {
        while let Some(Named { name, member, around, is_list }) = self.rest.pop() {
            (self.around, self.is_list) = (around, is_list);
            self.consts.scope().visit_declaration(name, member, &mut self);
        }
        self.found
    }

    /// Adds what `name`, or the member `members` of it, stands for.
    fn name(&mut self, name: &'a str, members: &[&'a str], is_list: bool) {
        let consts = self.consts;
        let import = consts.scope().import(name);
        // `ns.A` is an export of the module, any other member is one of a value.
        let exported = usize::from(import.is_some_and(|import| import.imported.is_none()));
        // `import {SHARED as Shared}`. What `default` is, only the file tells.
        let imported = import.and_then(|import| import.imported).filter(|name| *name != "default");
        let is_list = is_list
            || members.len() > exported
            || is_list_name(name)
            || imported.is_some_and(is_list_name)
            || members.last().is_some_and(|member| is_list_name(member));
        if import.is_none() {
            let member = members.first().copied();
            let named = Named { name, member, around: self.around, is_list };
            if self.seen.insert(named) {
                self.rest.push(named);
            }
        }
        #[cfg(feature = "cross_file_elision")]
        if is_list
            && let Some(import) = import
            && let Some(resolver) = consts.resolver()
        {
            let path: std::vec::Vec<&str> =
                import.imported.into_iter().chain(members.iter().copied()).collect();
            let lists = resolver.forwarded_lists(import.module, &path);
            if lists > 0 {
                self.found = self.found.max(LIMIT.min(self.around + lists));
            }
        }
    }

    fn is_class(&self, target: &Expression<'a>) -> bool {
        let evaluator = &self.evaluator;
        let value = match target.get_inner_expression() {
            Expression::Identifier(id) => evaluator.evaluate_name(id.name.into()),
            Expression::StaticMemberExpression(member) => match &member.object {
                Expression::Identifier(object) => {
                    let object = evaluator.evaluate_name(object.name.into());
                    evaluator.follow(object, [member.property.name.as_str()])
                }
                _ => return false,
            },
            _ => return false,
        };
        matches!(
            value,
            Value::Reference {
                kind: RefKind::Class(_) | RefKind::Import { target: Some(_), .. },
                ..
            }
        )
    }
}

impl<'a> Visit<'a> for Lists<'_, 'a> {
    fn visit_expression(&mut self, expr: &Expression<'a>) {
        let is_list = std::mem::take(&mut self.is_list);
        if let Expression::Identifier(id) = expr.get_inner_expression() {
            self.name(id.name.into(), &[], is_list);
        } else if let Some((name, members)) = member_path(expr, true) {
            self.name(name, &members, is_list);
        } else {
            walk::walk_expression(self, expr);
        }
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        let Some(target) = forward_ref_target(call, self.consts) else {
            // The callee
            self.is_list = true;
            return walk::walk_call_expression(self, call);
        };
        if self.around < LIMIT && !self.is_class(target) {
            self.around += 1;
            self.found = self.found.max(self.around);
            self.is_list = true;
            self.visit_expression(target);
            self.around -= 1;
        }
    }

    fn visit_member_expression(&mut self, member: &MemberExpression<'a>) {
        // The object
        self.is_list = true;
        walk::walk_member_expression(self, member);
    }

    fn visit_spread_element(&mut self, spread: &SpreadElement<'a>) {
        self.is_list = true;
        walk::walk_spread_element(self, spread);
    }

    fn visit_ts_type(&mut self, _: &TSType<'a>) {}
}

/// Whether `name` is written like that of a constant (`IMPORTS`, `sharedImports`), or says itself
/// that it is more than one class (`SharedImports`). Most components import nothing but classes of
/// other files, which are not read for this. [`unread_list_warnings`] finds most lists that this
/// misses, but not a default export, the list of a package, one that another file exports again
/// under such a name, or one that has its `forwardRef` from another file.
fn is_list_name(name: &str) -> bool {
    // `_MatInternalFormField`, `ɵNgNoValidate`
    let name = name.trim_start_matches(['_', 'ɵ']);
    !name.starts_with(|c: char| c.is_ascii_uppercase())
        || !name.contains(|c: char| c.is_ascii_lowercase())
        || ["Imports", "Components", "Directives", "Pipes", "Modules", "Declarations"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
}
