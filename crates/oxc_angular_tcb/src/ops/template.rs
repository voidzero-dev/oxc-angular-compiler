//! Ported from `@angular/compiler`, `src/typecheck/ops/template.ts`.

use oxc_angular_binder::changes::Change;
use oxc_angular_binder::t2_api::DirectiveOwner;
use oxc_angular_compiler::ast::r3::{R3BoundAttribute, R3Template, R3TemplateAttr};

use super::base::TcbOp;
use super::bindings::inputs_of;
use super::codegen::{
    Comments, Guard, TcbExpr, TcbIdentifier, declare_variable, push_statements_block,
    statement_buffer,
};
use super::context::Context;
use super::expression::push_tcb_expression;
use super::scope::Scope;
use crate::api::TemplateGuardType;
use crate::expression::Precedence;

/// A `TcbOp` which generates a variable for a `Template`'s context.
///
/// Executing this operation returns a reference to the template's context variable.
pub(crate) struct TcbTemplateContextOp;

impl<'t, 'a> TcbOp<'t, 'a> for TcbTemplateContextOp {
    // The declaration of the context variable is only needed when the context is actually
    // referenced.
    const OPTIONAL: bool = true;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        // Allocate a template ctx variable and declare it with an 'any' type. The type of this
        // variable may be narrowed as a result of template guard conditions.
        let ctx = tcb.allocate_id();
        scope.add_statement(tcb, declare_variable(&TcbExpr::from(ctx), TcbExpr::new("any")));
        Some(ctx)
    }
}

/// A `TcbOp` which descends into a `Template`'s children and generates type-checking code for
/// them.
///
/// This operation wraps the children's type-checking code in an `if` block, which may include one
/// or more type guard conditions that narrow types within the template body.
pub(crate) struct TcbTemplateBodyOp<'t, 'a> {
    pub(crate) template: &'t R3Template<'a>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbTemplateBodyOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        // An `if` will be constructed, within which the template's children will be type checked.
        // The `if` is used for two reasons: it creates a new syntactic scope, isolating variables
        // declared in the template's TCB from the outer context, and it allows any directives on
        // the templates to perform type narrowing of either expressions or the template's context.
        //
        // The guard is the `if` block's condition. Directives that exist on the template can
        // trigger guard expressions that serve to narrow types within the `if`. Collect these into
        // `guards` by processing the directives.
        let mut guards = Vec::new();
        add_directive_guards(tcb, scope, &mut guards, DirectiveOwner::Template(self.template));
        for directive in &self.template.directives {
            add_directive_guards(tcb, scope, &mut guards, DirectiveOwner::Directive(directive));
        }

        // A single guard will be used on its own, but two or more will be combined into binary AND
        // expressions, which start with the last one.
        if let Some(last) = guards.pop() {
            guards.insert(0, last);
        }
        let changes = tcb.config.changes;
        let guard = if changes.has(Change::OperandsAsText) {
            // Here upstream forgets the parentheses.
            let sources: Vec<_> = guards.into_iter().map(|guard| guard.source).collect();
            (!sources.is_empty())
                .then(|| Guard { source: sources.join(" && "), precedence: Precedence::And })
        } else {
            Guard::join(guards, Precedence::And, changes)
        };

        // Create a new Scope for the template. This constructs the list of operations for the
        // template children, as well as tracks bindings within the template.
        let template_scope = Scope::for_nodes(
            tcb,
            Some(scope),
            Some(self.template.into()),
            &self.template.children,
            guard,
        );

        // Render the template's `Scope` into its statements.
        let statements = template_scope.render(tcb);
        if statements.is_empty() {
            // As an optimization, don't generate the scope's block if it has no statements. This is
            // beneficial for templates that contain for example `<span *ngIf="first"></span>`, in
            // which case there's no need to render the `NgIf` guard expression. This seems like a
            // minor improvement, however it reduces the number of flow-node antecedents that
            // TypeScript needs to keep into account for such cases, resulting in an overall
            // reduction of type-checking time.
            return None;
        }

        let mut block = String::new();
        if let Some(guard) = template_scope.guard(tcb) {
            // The scope has a guard that needs to be applied, so wrap the template block into an
            // `if` statement containing the guard expression.
            block.push_str("if (");
            block.push_str(&guard.source);
            block.push_str(") ");
        }
        block.push_str("{\n");
        push_statements_block(&mut block, &statements, false);
        block.push('}');
        scope.add_statement(tcb, TcbExpr::new(block));
        None
    }
}

/// Collects the guards of the directives on a node.
fn add_directive_guards<'t, 'a>(
    tcb: &mut Context<'_, 't, 'a>,
    scope: Scope,
    guards: &mut Vec<Guard>,
    host_node: DirectiveOwner<'t, 'a>,
) {
    let Some(directives) = tcb.get_directives_of_node(host_node) else { return };
    let template_attrs = match host_node {
        DirectiveOwner::Template(template) => template.template_attrs.as_slice(),
        _ => &[],
    };

    for dir in directives.iter() {
        let instance = Scope::resolve_directive(tcb, host_node, dir);
        let class = tcb.env.reference_tcb_value(&dir.reference).into_string();

        // There are two kinds of guards. Template guards (ngTemplateGuards) allow type narrowing of
        // the expression passed to an @Input of the directive. Scan the directive to see if it has
        // any template guards, and generate them if needed.
        for guard in &dir.ng_template_guards {
            // For each template guard function on the directive, look for a binding to that input.
            let is_guarded = |input: &&R3BoundAttribute<'_>| input.name == guard.input_name;
            let Some(bound_input) = inputs_of(host_node).iter().find(is_guarded).or_else(|| {
                let mut bound = template_attrs.iter().filter_map(|attr| match attr {
                    R3TemplateAttr::Bound(attr) => Some(attr),
                    R3TemplateAttr::Text(_) => None,
                });
                bound.find(is_guarded)
            }) else {
                continue;
            };

            // If there is such a binding, generate an expression for it.
            let mut source = statement_buffer();
            if guard.guard_type == TemplateGuardType::Invocation {
                // Call the guard function on the directive with the directive instance and that
                // expression.
                source.push_str(&class);
                source.push_str(".ngTemplateGuard_");
                source.push_str(guard.input_name);
                source.push('(');
                instance.push_to(&mut source);
                source.push_str(", ");
            }

            // The expression has already been checked in the type constructor invocation, so
            // it should be ignored when used within a template guard.
            let mut comments = push_tcb_expression(&bound_input.value, &mut source, tcb, scope);
            comments.ignores_diagnostics = true;
            comments.push_to(&mut source);

            let precedence = if guard.guard_type == TemplateGuardType::Invocation {
                source.push(')');
                let span = tcb.offsets.value_text_span(bound_input);
                Comments::of_span(span).push_to(&mut source);
                Precedence::Other
            } else {
                Precedence::of(&bound_input.value, tcb.config.changes)
            };
            guards.push(Guard { source, precedence });
        }

        // The second kind of guard is a template context guard. This guard narrows the template
        // rendering context variable `ctx`.
        if dir.has_ng_template_context_guard && tcb.config.apply_template_context_guards {
            let ctx = Scope::resolve_node(tcb, host_node);
            let mut source = class;
            source.push_str(".ngTemplateContextGuard(");
            instance.push_to(&mut source);
            source.push_str(", ");
            ctx.push_to(&mut source);
            source.push(')');
            let mut comments = Comments::of_span(tcb.offsets.span(host_node.source_span()));
            comments.ignores_diagnostics =
                tcb.config.changes.has(Change::IgnoresTemplateContextGuards);
            comments.push_to(&mut source);
            guards.push(Guard { source, precedence: Precedence::Other });
        }
    }
}
