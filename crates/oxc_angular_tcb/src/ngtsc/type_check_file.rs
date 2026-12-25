//! Ported from `@angular/compiler-cli`, `src/ngtsc/typecheck/src/type_check_file.ts`.

use oxc_angular_project::ids::FileId;
use oxc_angular_project::registry::EmitInto;

use super::environment::{AddedTypeCtors, Environment, EnvironmentState};
use super::import_manager::ImportManager;
use super::reference_emit_environment::{
    ContextFile, FatalError, ReferenceEmitEnvironment, Services,
};
use super::source_file::SourceFile;
use super::tcb_adapter::{CheckedClass, generate_adapted_type_check_block};
use super::tcb_util::{TCB_FUNCTION_PREFIX, ensure_type_check_file_preparation_imports};
use crate::oob::OutOfBandDiagnosticRecorder;
use crate::ops::codegen::TcbExpr;
use crate::ops::context::TcbGenericContextBehavior;
use crate::schema::DomSchemaChecker;

/// An `Environment` representing the single type-checking file into which most (if not all) Type
/// Check Blocks (TCBs) will be generated.
///
/// The `TypeCheckFile` hosts multiple TCBs and allows the sharing of declarations (e.g. type
/// constructors) between them. Rather than return such declarations via `getPreludeStatements()`,
/// it hoists them to the top of the generated text.
pub struct TypeCheckFile<'t, 'r> {
    services: Services<'t, 'r>,
    /// The file as the blocks see it (`contextFile`): empty, or with the text of the source.
    pub context_file: ContextFile<'t>,
    /// The imports.
    pub import_manager: ImportManager<'t>,
    state: EnvironmentState<'t>,
    /// What its blocks need besides.
    pub added_type_ctors: Option<AddedTypeCtors<'t>>,
    copied_source_origin: Option<FileId>,
    next_tcb_id: u32,
    /// The blocks, each with a line break after it.
    tcb_statements: String,
    source_content: String,
}

impl<'t, 'r: 't> TypeCheckFile<'t, 'r> {
    /// The check file of a source file. `adds_type_ctors` is whether there are
    /// [`AddedTypeCtors`].
    pub fn new(services: Services<'t, 'r>, source: FileId, adds_type_ctors: bool) -> Self {
        Self {
            services,
            context_file: ContextFile { into: EmitInto::CheckFile(source), source: None },
            import_manager: ImportManager::new(services.allocator),
            state: EnvironmentState::default(),
            added_type_ctors: adds_type_ctors.then(AddedTypeCtors::default),
            copied_source_origin: None,
            next_tcb_id: 1,
            tcb_statements: String::new(),
            source_content: String::new(),
        }
    }

    /// The source file whose text this has a copy of.
    pub fn copied_source_origin(&self) -> Option<FileId> {
        self.copied_source_origin
    }

    /// Says that the file will have a copy of the text of `file`, so that a class of it is known by
    /// its name.
    pub fn set_copied_source_origin(&mut self, file: FileId, source: &'t SourceFile<'t>) {
        if self.copied_source_origin != Some(file) {
            self.copied_source_origin = Some(file);
            self.context_file.source = Some(source);
        }
    }

    /// Sets the text that the file starts with.
    pub fn set_source_content(&mut self, text: String) {
        self.source_content = text;
    }

    /// Adds the block of a class.
    ///
    /// # Errors
    /// If something in it cannot be named here.
    pub fn add_type_check_block(
        &mut self,
        class: &'t CheckedClass<'t, '_, 'r>,
        dom_schema_checker: &mut dyn DomSchemaChecker,
        oob_recorder: &mut dyn OutOfBandDiagnosticRecorder,
        generic_context_behavior: TcbGenericContextBehavior,
    ) -> Result<(), FatalError> {
        let fn_id = format!("{TCB_FUNCTION_PREFIX}{}", self.next_tcb_id);
        self.next_tcb_id += 1;
        let env = Environment {
            base: ReferenceEmitEnvironment {
                services: self.services,
                import_manager: &mut self.import_manager,
                context_file: self.context_file,
                error: None,
            },
            state: &mut self.state,
            added_type_ctors: self.added_type_ctors.as_mut(),
            copied_source_origin: self.copied_source_origin,
            is_type_check_file: true,
        };
        generate_adapted_type_check_block(
            env,
            class,
            &fn_id,
            generic_context_behavior,
            dom_schema_checker,
            oob_recorder,
            &mut self.tcb_statements,
        )?;
        self.tcb_statements.push('\n');
        Ok(())
    }

    /// Makes the text of the file.
    pub fn render(mut self) -> String {
        let mut source = std::mem::take(&mut self.source_content);
        if self.copied_source_origin.is_none() {
            // NOTE: We are conditionally adding imports whenever we discover signal inputs. This
            // has a risk of changing the import graph of the TypeScript program, degrading
            // incremental program re-use due to program structure changes. For type check block
            // files, we are ensuring an import to e.g. `@angular/core` always exists to guarantee a
            // stable graph.
            ensure_type_check_file_preparation_imports(&mut ReferenceEmitEnvironment {
                services: self.services,
                import_manager: &mut self.import_manager,
                context_file: self.context_file,
                error: None,
            });
            // Without a source there is no import to update.
            let changes = self.import_manager.finalize(None);
            for (index, import) in changes.new_imports.iter().enumerate() {
                source.push_str(if index == 0 { "" } else { "\n" });
                source.push_str(import);
                source.push(';');
            }
        }
        source.push('\n');
        push_statements(&mut source, &self.state.pipe_inst_statements);
        push_statements(&mut source, &self.state.type_ctor_statements);
        source.push('\n');
        source.push_str(&self.tcb_statements);

        // Ensure the template type-checking file is an ES module. Otherwise, it's interpreted as
        // some kind of global namespace in TS, which forces a full re-typecheck of the user's
        // program that is somehow more expensive than the initial parse.
        source.push_str("\nexport const IS_A_MODULE = true;\n");
        source
    }
}

fn push_statements(out: &mut String, statements: &[TcbExpr]) {
    for statement in statements {
        statement.print_to(out);
        out.push_str(";\n");
    }
}
