//! How a program finds the files of imports.
//!
//! `ngc` gives TypeScript a host with `resolveModuleNames`. That only tells the name of a module, and
//! not whether an `import` or a `require` asks for it. So in the projects of `node16` and
//! `nodenext`, each import is resolved like a `require`: `./file` needs no extension, and a package
//! gives what it has for `require`. All other rules still go by the mode of the import.

use tsrs_compiler::CreateModuleResolver;
use tsrs_core::{P, ResolutionMode};
use tsrs_module::{
    DiagAndArgs, ResolutionData, ResolvedModule, ResolvedModuleBuilder, ResolvedProjectReference,
    ResolvedTypeReferenceDirective, Resolver, new_resolver,
};

/// A resolver that is not told the modes of the imports.
struct WithoutModes<R>(R);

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

impl<R: Resolver> Resolver for WithoutModes<R> {
    fn resolve_module_name(
        &self,
        name: &str,
        containing_file: &str,
        _mode: ResolutionMode,
        redirect: Option<&dyn ResolvedProjectReference>,
    ) -> Result<(P<ResolvedModule>, Vec<DiagAndArgs>), String> {
        let mode = ResolutionMode::NONE;
        let (module, trace) = self.0.resolve_module_name(name, containing_file, mode, redirect)?;
        Ok((without_reasons(module), trace))
    }

    fn resolve_module_name_from_directory(
        &self,
        name: &str,
        containing_directory: &str,
        mode: ResolutionMode,
    ) -> Result<(P<ResolvedModule>, Vec<DiagAndArgs>), String> {
        self.0.resolve_module_name_from_directory(name, containing_directory, mode)
    }

    fn resolve_type_reference_directive(
        &self,
        name: &str,
        containing_file: &str,
        mode: ResolutionMode,
        redirect: Option<&dyn ResolvedProjectReference>,
    ) -> (P<ResolvedTypeReferenceDirective>, Vec<DiagAndArgs>) {
        self.0.resolve_type_reference_directive(name, containing_file, mode, redirect)
    }

    fn get_resolution_data(&self) -> P<ResolutionData> {
        self.0.get_resolution_data()
    }
}

/// The resolver for the option of the same name of a program.
pub(crate) fn create_module_resolver() -> CreateModuleResolver {
    std::sync::Arc::new(|options| Box::new(WithoutModes(new_resolver(options).with_shared_paths())))
}
