//! The options of a project that decide what its metadata is.

use oxc_angular_binder::changes::Changes;
use oxc_angular_compiler::AngularVersion;

/// Options of the `angularCompilerOptions` and `compilerOptions` that the metadata and the way to
/// refer to a class depend on.
///
/// The caller reads the tsconfig. Options that only the check files depend on are
/// `TypeCheckingConfig` of `oxc_angular_tcb`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// The version of `@angular/core`; `None` for the newest. Before 19, a class without
    /// `standalone` is not standalone.
    pub angular_version: Option<AngularVersion>,
    /// What the version changed in the errors.
    pub changes: Changes,
    /// The default of `@Component.preserveWhitespaces`.
    pub preserve_whitespaces: bool,
    /// `strictInjectionParameters`
    pub strict_injection_parameters: bool,
    /// `strictStandalone`
    pub strict_standalone: bool,
    /// `compilationMode: 'partial'`: the files of NgModules cannot set what a component uses, so a
    /// cycle of imports is an error.
    pub is_partial: bool,
    /// `compilationMode: 'experimental-local'`: nothing that needs other files is looked at.
    pub is_local: bool,
    /// `compileNonExportedClasses: false`
    pub skips_non_exported_classes: bool,
    /// `generateDeepReexports` without an entry point: the file of an NgModule exports what the
    /// NgModule exports.
    pub generates_deep_reexports: bool,
    /// `_enableSelectorless`.
    pub enable_selectorless: bool,
    /// `typeCheckHostBindings`: the type check looks at directives too, not only at components.
    pub checks_host_bindings: bool,
    /// `onlyExplicitDeferDependencyImports`: `@defer` does not load what `imports` names.
    pub only_explicit_defers: bool,
    /// The absolute `rootDirs` of the tsconfig. If it has them, ngtsc writes the import of a file
    /// in one of them relative to these (`LogicalProjectStrategy`).
    pub root_dirs: Vec<String>,
    /// Whether an ES module has to name the output of a file to import it: `./a.js`. The check
    /// files of ngtsc import `./a`, as they are no ES modules, whatever the `package.json` says.
    /// Here a check file is what the source file is.
    pub needs_extensions: bool,
    /// The absolute directories in which the URL of a resource starts that has a `/` first:
    /// `rootDirs`, else `rootDir`, else the current directory (`NgCompilerAdapter.rootDirs`).
    pub resource_dirs: Vec<String>,
}
