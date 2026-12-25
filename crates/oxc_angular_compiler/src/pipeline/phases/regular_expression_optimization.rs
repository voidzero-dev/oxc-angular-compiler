//! Regular expression optimization phase.
//!
//! Hoists regular expression literals to shared constants, so that a binding does not
//! create a new `RegExp` on each change detection. A regex with a flag that makes it keep
//! state (such as `g`) stays where it is.
//!
//! Ported from Angular's `template/pipeline/src/phases/regular_expression_optimization.ts`.

use std::cell::RefCell;

use oxc_allocator::{Allocator, Box};

use crate::AngularVersion;
use crate::ast::expression::AngularExpression;
use crate::ir::expression::{
    IrExpression, VisitorContextFlag, transform_expressions_in_create_op,
    transform_expressions_in_update_op,
};
use crate::ir::list::{CreateOpList, UpdateOpList};
use crate::output::ast::{OutputExpression, ReadVarExpr};
use crate::pipeline::compilation::{ComponentCompilationJob, HostBindingCompilationJob};
use crate::pipeline::constant_pool::ConstantPool;
use crate::pipeline::expression_store::ExpressionStore;

/// Optimizes the regular expressions used in a template's expressions.
///
/// Ported from Angular's `optimizeRegularExpressions` phase.
pub fn optimize_regular_expressions(job: &mut ComponentCompilationJob<'_>) {
    let ComponentCompilationJob {
        allocator, pool, expressions, root, views, angular_version, ..
    } = job;
    let optimizer =
        Optimizer { allocator, expressions, version: *angular_version, pool: RefCell::new(pool) };
    optimizer.optimize_create_ops(&mut root.create);
    optimizer.optimize_update_ops(&mut root.update);
    for view in views.values_mut() {
        optimizer.optimize_create_ops(&mut view.create);
        optimizer.optimize_update_ops(&mut view.update);
    }
}

/// Host version of [`optimize_regular_expressions`].
pub fn optimize_regular_expressions_for_host(job: &mut HostBindingCompilationJob<'_>) {
    let HostBindingCompilationJob { allocator, pool, expressions, root, angular_version, .. } = job;
    let optimizer =
        Optimizer { allocator, expressions, version: *angular_version, pool: RefCell::new(pool) };
    optimizer.optimize_create_ops(&mut root.create);
    optimizer.optimize_update_ops(&mut root.update);
}

struct Optimizer<'s, 'a> {
    allocator: &'a Allocator,
    expressions: &'s ExpressionStore<'a>,
    version: Option<AngularVersion>,
    pool: RefCell<&'s mut ConstantPool<'a>>,
}

impl<'a> Optimizer<'_, 'a> {
    fn optimize_create_ops(&self, ops: &mut CreateOpList<'a>) {
        for op in ops.iter_mut() {
            transform_expressions_in_create_op(
                op,
                &|expr, _flags| self.optimize(expr),
                VisitorContextFlag::NONE,
            );
        }
    }

    fn optimize_update_ops(&self, ops: &mut UpdateOpList<'a>) {
        for op in ops.iter_mut() {
            transform_expressions_in_update_op(
                op,
                &|expr, _flags| self.optimize(expr),
                VisitorContextFlag::NONE,
            );
        }
    }

    /// Replaces a regex literal by its pooled constant. Ingestion splits an expression into
    /// its parts, so a literal is always a leaf of its own here.
    fn optimize(&self, expr: &mut IrExpression<'a>) {
        let ast = match expr {
            IrExpression::ExpressionRef(id) => self.expressions.get(*id),
            IrExpression::Ast(ast) => ast,
            _ => return,
        };
        let AngularExpression::RegularExpressionLiteral(regex) = ast else { return };
        if !self.can_optimize_regex(regex.flags.as_deref().unwrap_or("")) {
            return;
        }
        let name = self.pool.borrow_mut().pool_regex(regex.body, regex.flags);
        *expr = IrExpression::OutputExpr(Box::new_in(
            OutputExpression::ReadVar(Box::new_in(
                ReadVarExpr { name, source_span: None },
                &self.allocator,
            )),
            &self.allocator,
        ));
    }

    /// Whether a regex with these flags can be shared. 22.0.1 replaced the check for the
    /// `g` flag by a list of the flags that are known to be safe, which leaves out `y`.
    fn can_optimize_regex(&self, flags: &str) -> bool {
        if self.version.is_none_or(|v| v.is_at_least(22, 0, 1)) {
            flags.bytes().all(|flag| matches!(flag, b'd' | b'i' | b'm' | b's' | b'u' | b'v'))
        } else {
            !flags.contains('g')
        }
    }
}
