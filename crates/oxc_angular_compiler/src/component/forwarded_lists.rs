//! `forwardRef(() => [A, B])` in the `imports` of a component.
//!
//! ngtsc reads through the `forwardRef` and has the classes of the list
//! (`validateAndFlattenComponentImports`). `ɵɵgetComponentDepsFactory` flattens `imports` first, and
//! only then resolves each entry (`computeStandaloneComponentScope` of `@angular/core`), so it takes
//! the list for a class, and the component has no dependencies.

use oxc_ast::ast::{
    CallExpression, Expression, IdentifierReference, StaticMemberExpression, TSType,
};
use oxc_ast_visit::{Visit, walk};
use rustc_hash::FxHashSet;

use crate::directive::{Evaluator, RefKind, StringConsts, Value, forward_ref_target};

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

/// A variable or function `name` of the file, or the `member` of a class.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Named<'a> {
    name: &'a str,
    member: Option<&'a str>,
    /// See [`Lists::around`].
    around: u8,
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
        }
    }

    /// Reads what the names that were found stand for. The result is what [`forwarded_lists`] has.
    fn read_named(mut self) -> u8 {
        while let Some(Named { name, member, around }) = self.rest.pop() {
            self.around = around;
            self.consts.scope().visit_declaration(name, member, &mut self);
        }
        self.found
    }

    /// Adds what `path`, a name and its members, stands for.
    fn name(&mut self, path: &[&'a str]) {
        let [name, ref members @ ..] = *path else { return };
        let member = members.first().copied();
        let consts = self.consts;
        let import = consts.scope().import(name);
        if import.is_none() {
            let named = Named { name, member, around: self.around };
            if self.seen.insert(named) {
                self.rest.push(named);
            }
        }
        #[cfg(feature = "cross_file_elision")]
        if let Some(import) = import
            && let Some(resolver) = consts.resolver()
            && (is_constant(name) || path.last().is_some_and(|name| is_constant(name)))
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
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        let Some(target) = forward_ref_target(call, self.consts) else {
            return walk::walk_call_expression(self, call);
        };
        if self.around < LIMIT && !self.is_class(target) {
            self.around += 1;
            self.found = self.found.max(self.around);
            self.visit_expression(target);
            self.around -= 1;
        }
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.name(&[id.name.into()]);
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        let mut path = vec![member.property.name.into()];
        let mut object = &member.object;
        while let Expression::StaticMemberExpression(member) = object {
            path.push(member.property.name.into());
            object = &member.object;
        }
        let Expression::Identifier(id) = object else {
            return walk::walk_static_member_expression(self, member);
        };
        path.push(id.name.into());
        path.reverse();
        self.name(&path);
    }

    fn visit_ts_type(&mut self, _: &TSType<'a>) {}
}

/// Whether `name` is written like that of a constant (`IMPORTS`, `sharedImports`), and not of a
/// class. Most components import nothing but classes of other files, which are not read for this.
#[cfg(feature = "cross_file_elision")]
fn is_constant(name: &str) -> bool {
    // `_MatInternalFormField`, `ɵNgNoValidate`
    let name = name.trim_start_matches(['_', 'ɵ']);
    !name.starts_with(|c: char| c.is_ascii_uppercase())
        || !name.contains(|c: char| c.is_ascii_lowercase())
}
