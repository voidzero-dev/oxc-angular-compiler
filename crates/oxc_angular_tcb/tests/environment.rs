//! A [`TcbEnvironment`] that gives the recorded answers.

use oxc_angular_binder::t2_api::DirectiveId;
use oxc_angular_tcb::api::{
    TcbDirectiveMetadata, TcbEnvironment, TcbPipeMetadata, TcbReferenceMetadata, TypeCheckingConfig,
};
use oxc_angular_tcb::ops::codegen::TcbExpr;
use rustc_hash::FxHashMap;

use crate::golden;

/// A directive of the bound target, by its id.
pub struct ConvertedDirective<'t> {
    /// `describe::directive_name`.
    pub name: String,
    /// `None` if upstream did not convert it.
    pub metadata: Option<TcbDirectiveMetadata<'t>>,
}

pub struct Environment<'t> {
    config: TypeCheckingConfig,
    answers: &'t golden::Environment,
    directives: &'t [ConvertedDirective<'t>],
    /// The number of calls of `get_prelude_statements`.
    preludes: usize,
    /// The requests that change upstream's environment, in the order they were first made.
    pub changes: Vec<String>,
}

impl<'t> Environment<'t> {
    pub fn new(
        config: TypeCheckingConfig,
        answers: &'t golden::Environment,
        directives: &'t [ConvertedDirective<'t>],
    ) -> Self {
        Self { config, answers, directives, preludes: 0, changes: Vec::new() }
    }

    fn request(&mut self, label: String) {
        if self.answers.changes.contains(&label) && !self.changes.contains(&label) {
            self.changes.push(label);
        }
    }

    fn answer(&mut self, kind: &str, answers: &FxHashMap<String, String>, key: &str) -> TcbExpr {
        let Some(text) = answers.get(key) else {
            panic!("ngtsc does not ask for the {kind} {key}")
        };
        self.request(format!("{kind} {key}"));
        TcbExpr::new(text)
    }
}

impl<'t> TcbEnvironment<'t> for Environment<'t> {
    fn config(&self) -> &TypeCheckingConfig {
        &self.config
    }

    fn reference_tcb_value(&mut self, reference: &TcbReferenceMetadata<'t>) -> TcbExpr {
        self.answer("reference", &self.answers.references, reference.key)
    }

    fn reference_external_symbol(&mut self, module_name: &str, name: &str) -> TcbExpr {
        self.answer("symbol", &self.answers.symbols, &format!("{module_name}#{name}"))
    }

    fn pipe_inst(&mut self, pipe: &TcbPipeMetadata<'t>) -> TcbExpr {
        self.answer("pipe", &self.answers.pipes, pipe.reference.key)
    }

    fn type_ctor_for(&mut self, dir: &TcbDirectiveMetadata<'t>) -> TcbExpr {
        self.answer("constructor", &self.answers.constructors, dir.reference.key)
    }

    fn get_prelude_statements(&mut self) -> Vec<TcbExpr> {
        let statements = &self.answers.prelude[self.preludes];
        self.preludes += 1;
        statements.iter().map(TcbExpr::new).collect()
    }

    fn directive(&mut self, id: DirectiveId) -> &'t TcbDirectiveMetadata<'t> {
        let ConvertedDirective { name, metadata } = &self.directives[id.0 as usize];
        let Some(metadata) = metadata else {
            panic!("ngtsc does not ask for the directive {name}")
        };
        self.request(format!("directive {name}"));
        metadata
    }
}
