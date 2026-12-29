//! How a program finds the files of imports.
//!
//! `ngc` gives TypeScript a host with `resolveModuleNames`. That only tells the name of a module, and
//! not whether an `import` or a `require` asks for it. So in the projects of `node16` and
//! `nodenext`, each import is resolved like a `require`: `./file` needs no extension, and a package
//! gives what it has for `require`. All other rules still go by the mode of the import.
//!
//! A `/// <reference types>` with a `resolution-mode` keeps its mode, and can have options of its
//! own ([`References`]).

use std::sync::Arc;

use tsrs_compiler::CreateModuleResolver;
use tsrs_core::{CompilerOptions, P, ResolutionMode};
use tsrs_module::{
    DefaultResolver, DiagAndArgs, ResolutionData, ResolutionHost, ResolvedModule,
    ResolvedModuleBuilder, ResolvedProjectReference, ResolvedTypeReferenceDirective, Resolver,
    ResolverOptions, new_resolver,
};
use tsrs_vfs::FS;

/// What a reference with a mode is resolved with, if that is not the same as for imports.
#[derive(Clone)]
pub(crate) struct References {
    /// The files, with each `package.json` as it is for them.
    pub packages: Arc<dyn FS>,
    pub options: CompilerOptions,
    pub current_directory: String,
}

impl ResolutionHost for References {
    fn fs(&self) -> &dyn FS {
        &*self.packages
    }
    fn get_current_directory(&self) -> &str {
        &self.current_directory
    }
}

/// A resolver that is not told the modes of the imports.
struct WithoutModes {
    imports: DefaultResolver<'static>,
    /// See [`References`].
    references: Option<DefaultResolver<'static>>,
}

/// `resolveModuleNames` has nothing to say of a module that is not found, such as where types for it
/// would be.
fn without_reasons(module: P<ResolvedModule>) -> P<ResolvedModule> {
    if module.alternate_result.is_empty() && module.resolution_diagnostics.is_empty() {
        return module;
    }
    P::new(
        ResolvedModuleBuilder {
            resolution_diagnostics: &[],
            resolved_file_name: module.resolved_file_name,
            original_path: module.original_path,
            extension: module.extension(),
            resolved_using_ts_extension: module.resolved_using_ts_extension,
            resolved_using_extra_extensions: module.resolved_using_extra_extensions,
            package_id: module.package_id,
            is_external_library_import: module.is_external_library_import,
            is_custom_resolution: module.is_custom_resolution,
            alternate_result: "",
            unclaimed_content_mapper_file: module.unclaimed_content_mapper_file,
        }
        .finish(),
    )
}

impl Resolver for WithoutModes {
    fn resolve_module_name(
        &self,
        name: &str,
        containing_file: &str,
        _mode: ResolutionMode,
        redirect: Option<&dyn ResolvedProjectReference>,
    ) -> Result<(P<ResolvedModule>, Vec<DiagAndArgs>), String> {
        let mode = ResolutionMode::NONE;
        let (module, trace) =
            self.imports.resolve_module_name(name, containing_file, mode, redirect)?;
        Ok((without_reasons(module), trace))
    }

    fn resolve_module_name_from_directory(
        &self,
        name: &str,
        containing_directory: &str,
        mode: ResolutionMode,
    ) -> Result<(P<ResolvedModule>, Vec<DiagAndArgs>), String> {
        self.imports.resolve_module_name_from_directory(name, containing_directory, mode)
    }

    fn resolve_type_reference_directive(
        &self,
        name: &str,
        containing_file: &str,
        mode: ResolutionMode,
        redirect: Option<&dyn ResolvedProjectReference>,
    ) -> (P<ResolvedTypeReferenceDirective>, Vec<DiagAndArgs>) {
        let references = self.references.as_ref().filter(|_| mode != ResolutionMode::NONE);
        let resolver: &dyn Resolver = references.unwrap_or(&self.imports);
        resolver.resolve_type_reference_directive(name, containing_file, mode, redirect)
    }

    fn get_resolution_data(&self) -> P<ResolutionData> {
        self.imports.get_resolution_data()
    }
}

/// The resolver for the option of the same name of a program.
pub(crate) fn create_module_resolver(references: Option<References>) -> CreateModuleResolver {
    Arc::new(move |options| {
        // The memory is that of the program, which is made here.
        let references = references.clone().map(|references| {
            let options = P::new(references.options.clone());
            new_resolver(ResolverOptions::new(P::new(references).get(), options))
        });
        let imports = new_resolver(options).with_shared_paths();
        Box::new(WithoutModes { imports, references })
    })
}
