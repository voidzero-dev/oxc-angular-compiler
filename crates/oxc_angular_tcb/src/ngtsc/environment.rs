//! Ported from `@angular/compiler-cli`, `src/ngtsc/typecheck/src/environment.ts`.

use oxc_angular_binder::property_mapping::ClassPropertyMapping;
use oxc_angular_project::ids::{ClassId, FileId};
use rustc_hash::FxHashMap;

use super::reference_emit_environment::ReferenceEmitEnvironment;
use super::type_constructor::generate_type_ctor_declaration_fn;
use crate::api::{
    AddedTypeCtor, TcbDirectiveMetadata, TcbInputMapping, TcbPipeMetadata, TypeCtorMetadata,
};
use crate::ops::codegen::TcbExpr;

/// What an environment has generated. The blocks of a check file share it, and an inline block has
/// its own.
#[derive(Default)]
pub struct EnvironmentState<'t> {
    /// The expressions of the type constructors, by the key of the directive.
    type_ctors: FxHashMap<&'t str, String>,
    /// Their declarations.
    pub type_ctor_statements: Vec<TcbExpr>,
    /// The expressions of the pipes, by their key.
    pipe_insts: FxHashMap<&'t str, String>,
    /// Their declarations.
    pub pipe_inst_statements: Vec<TcbExpr>,
}

impl EnvironmentState<'_> {
    /// The name of the next type constructor that is declared.
    fn next_type_ctor(&self) -> String {
        format!("_ctor{}", self.type_ctor_statements.len() + 1)
    }
}

/// The type constructors that a check file wants where there is no inline code
/// ([`AddedTypeCtor`]).
#[derive(Default)]
pub struct AddedTypeCtors<'t> {
    /// Those in the copy of the source.
    pub members: Vec<TypeCtorMember<'t>>,
    /// The classes with one at the end of their file, each once.
    pub exports: Vec<ClassId>,
}

/// A type constructor that is a static method of its class.
pub struct TypeCtorMember<'t> {
    /// The class.
    pub class: ClassId,
    /// Its inputs.
    pub inputs: ClassPropertyMapping<TcbInputMapping<'t>>,
    /// See [`TcbDirectiveMetadata::coerced_input_fields`].
    pub coerced_input_fields: Vec<&'t str>,
}

/// A context which hosts one or more Type Check Blocks (TCBs).
///
/// An `Environment` supports the generation of TCBs by tracking necessary imports, declarations of
/// type constructors, and other statements beyond the type-checking code within the TCB itself.
/// Through method calls on `Environment`, the TCB generator can request `TcbExpr`s which reference
/// declarations in the `Environment` for these artifacts.
pub struct Environment<'e, 't, 'r> {
    /// The file and its imports.
    pub base: ReferenceEmitEnvironment<'e, 't, 'r>,
    /// What was generated.
    pub state: &'e mut EnvironmentState<'t>,
    /// Collects what has to be written elsewhere. `None` if the type constructors are inline code, or
    /// nobody writes them.
    pub added_type_ctors: Option<&'e mut AddedTypeCtors<'t>>,
    /// The source file whose text the context file is a copy of.
    pub copied_source_origin: Option<FileId>,
    /// Whether the statements are at the top of the check file, and not in the block
    /// (`TypeCheckFile` overrides `getPreludeStatements`).
    pub is_type_check_file: bool,
}

impl<'t, 'r: 't> Environment<'_, 't, 'r> {
    /// Get an expression referring to a type constructor for the given directive.
    ///
    /// Depending on the shape of the directive itself, this could be either a reference to a
    /// declared type constructor, or to an inline type constructor.
    pub fn type_ctor_for(&mut self, dir: &TcbDirectiveMetadata<'t>) -> TcbExpr {
        let key = dir.reference.key;
        if let Some(known) = self.state.type_ctors.get(key) {
            return TcbExpr::new(known.as_str());
        }
        let node_type_ref = |env: &mut Self| env.base.reference_tcb_value(&dir.reference);
        let expression = if let Some(AddedTypeCtor::Export { module, name }) = dir.added_type_ctor {
            if dir.reference.unexported_diagnostic.is_some() {
                // It is an error all the same that the class cannot be named.
                let _ = node_type_ref(self);
            }
            let fn_name = self.state.next_type_ctor();
            let mut statement = format!("const {fn_name}: ");
            self.base.reference_external_symbol(module, name).print_to(&mut statement);
            statement.push_str(" = null!");
            self.state.type_ctor_statements.push(TcbExpr::new(statement));
            fn_name
        } else if dir.requires_inline_type_ctor {
            // The constructor has already been created inline, we just need to construct a
            // reference to it.
            let mut expression = node_type_ref(self).into_string();
            expression.push_str(".ngTypeCtor");
            expression
        } else {
            let fn_name = self.state.next_type_ctor();
            let node_type_ref = node_type_ref(self).into_string();
            let meta = TypeCtorMetadata {
                fn_name: &fn_name,
                body: true,
                inputs: &dir.inputs,
                coerced_input_fields: &dir.coerced_input_fields,
            };
            let type_params = dir.type_parameters.as_deref().unwrap_or_default();
            let base = &mut self.base;
            let type_ctor =
                generate_type_ctor_declaration_fn(base, &meta, &node_type_ref, type_params);
            self.state.type_ctor_statements.push(type_ctor);
            fn_name
        };
        self.state.type_ctors.insert(key, expression.clone());
        TcbExpr::new(expression)
    }

    /// Get an expression referring to an instance of the given pipe.
    pub fn pipe_inst(&mut self, pipe: &TcbPipeMetadata<'t>) -> TcbExpr {
        let key = pipe.reference.key;
        if let Some(known) = self.state.pipe_insts.get(key) {
            return TcbExpr::new(known.as_str());
        }
        let pipe_type = self.base.reference_tcb_value(&pipe.reference);
        let pipe_inst_id = format!("_pipe{}", self.state.pipe_inst_statements.len() + 1);
        let mut statement = format!("var {pipe_inst_id} = null! as ");
        pipe_type.print_to(&mut statement);
        self.state.pipe_inst_statements.push(TcbExpr::new(statement));
        self.state.pipe_insts.insert(key, pipe_inst_id.clone());
        TcbExpr::new(pipe_inst_id)
    }

    /// The statements that the block has to start with.
    pub fn get_prelude_statements(&self) -> Vec<TcbExpr> {
        if self.is_type_check_file {
            return Vec::new();
        }
        let EnvironmentState { pipe_inst_statements, type_ctor_statements, .. } = &*self.state;
        pipe_inst_statements.iter().chain(type_ctor_statements).cloned().collect()
    }
}
