//! NAPI bindings for the Angular compiler.
//!
//! This crate provides Node.js bindings for the Oxc Angular compiler,
//! enabling fast template compilation and HMR support in build tools.

#![allow(clippy::needless_pass_by_value)]

#[cfg(all(
    feature = "allocator",
    not(any(target_arch = "arm", target_os = "freebsd", target_family = "wasm"))
))]
#[global_allocator]
static ALLOC: mimalloc_safe::MiMalloc = mimalloc_safe::MiMalloc;

mod one_of;
pub mod typecheck;
mod utf16;

use std::collections::HashMap;

use indexmap::IndexMap;
use napi::{Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;

use oxc_allocator::Allocator;
use oxc_angular_compiler::linker::UnknownDeclarationVersionHandling;
use oxc_angular_compiler::parser::{
    DepthLimits, MAX_CALL_STACK_ERROR, on_large_stack, source_fits, with_depth_limits,
};
use oxc_angular_compiler::{
    AngularVersion as RustAngularVersion, ChangeDetectionStrategy as RustChangeDetectionStrategy,
    CompilationMode, HmrForm, HmrTemplateFields, HmrUpdateModuleOptions,
    HostMetadataInput as RustHostMetadataInput, LineIndex, Prerelease as RustPrerelease,
    TransformOptions as RustTransformOptions, ViewEncapsulation as RustViewEncapsulation,
    build_ctor_params_metadata_in as core_build_ctor_params_metadata,
    build_decorator_metadata_array as core_build_decorator_metadata_array,
    build_prop_decorators_metadata_in as core_build_prop_decorators_metadata,
    compile_template_for_hmr, compile_template_to_js_with_options,
    encapsulate_style_for_version as rust_encapsulate_style_for_version,
    generate_hmr_update_module, generate_hmr_update_module_from_js, generate_style_update_module,
    styles::{
        StyleBrowsers, StyleFeatures, StyleTargets as RustStyleTargets,
        minify_component_style as rust_minify_component_style,
    },
};
use oxc_diagnostics::{
    GraphicalReportHandler, GraphicalTheme, LabeledSpan, NamedSource, OxcDiagnostic,
};
use oxc_napi::{OxcError, Severity};
use oxc_span::Span;

use one_of::OneOf;
use utf16::Utf16String;

/// The depth limits a compilation first runs with, on the calling thread. At these
/// limits it needs at most about 1 MiB of stack more than a flat template (about
/// 10 KiB per template level and 2 KiB per expression level in an optimized build,
/// 30 KiB and 120 KiB in an unoptimized one), which any thread that calls the
/// binding has. Nested CSS rules need about 0.6 KiB per level (1.25 KiB in an
/// unoptimized build). A TypeScript source needs 1 to 5 KiB per level (about 40 KiB in
/// an unoptimized build). The values of about 150 files that lead to each other fit in
/// the stack for those. Real templates, stylesheets, sources and values rarely nest deeper.
const INLINE_DEPTH_LIMITS: DepthLimits = if cfg!(debug_assertions) {
    DepthLimits { template: 8, expression: 8, css: 64, source: 32, value_stack: 1 << 20 }
} else {
    DepthLimits { template: 32, expression: 64, css: 256, source: 256, value_stack: 512 << 10 }
};

/// The text of a source, with U+FFFD for each lone surrogate.
///
/// The functions that compile on another thread take sources as a [`Utf16String`]
/// and call this there. Node reads arguments on its main thread, and to get UTF-8
/// it goes over each character of a string twice. UTF-16 it copies at once.
fn utf8_text(source: &[u16]) -> String {
    const BLOCK: usize = 64;
    let mut text = String::with_capacity(source.len());
    let mut rest = source;
    while let Some((block, after)) = rest.split_first_chunk::<BLOCK>() {
        #[expect(clippy::cast_possible_truncation)]
        let bytes = block.map(|unit| unit as u8);
        if block.iter().fold(0, |all, unit| all | unit) < 0x80
            && let Ok(ascii) = std::str::from_utf8(&bytes)
        {
            text.push_str(ascii);
            rest = after;
        } else {
            // Not between the two units of a character.
            let is_cut = (0xD800..0xDC00).contains(&block[BLOCK - 1]);
            let (block, after) = rest.split_at(BLOCK - usize::from(is_cut));
            text.push_str(&String::from_utf16_lossy(block));
            rest = after;
        }
    }
    text.push_str(&String::from_utf16_lossy(rest));
    text
}

/// Runs `compile` so that a deep template, expression or source cannot overflow the
/// stack and abort the process.
///
/// The compiler recurses over templates, expressions and the source, and the stack of the
/// thread that calls the binding is not ours to size (Node's main thread, a libuv
/// worker, another runtime's thread). So `compile` first runs here with low depth
/// limits (`INLINE_DEPTH_LIMITS`), which costs nothing. Only when its input nests
/// deeper does it run again, on a new thread with a large stack ([`on_large_stack`]) and
/// the compiler's own limits, beyond which the input is reported, not compiled. (Handing
/// every compilation to another thread made a compilation up to almost 3 times as slow on
/// a busy machine.)
///
/// # Errors
///
/// [`NoCompileThread`] when the input nests deeper than `INLINE_DEPTH_LIMITS` and
/// that thread cannot start. Its result is not a success: CSS rules nested deeper
/// than the limit are kept as written without an error, so each caller reports
/// [`NoCompileThread::message`] as an error.
fn compile_guarded<T: Send>(compile: impl Fn() -> T + Sync) -> Result<T, NoCompileThread<T>> {
    let shallow = match with_depth_limits(INLINE_DEPTH_LIMITS, &compile) {
        Ok(value) => return Ok(value),
        Err(shallow) => shallow,
    };
    // Tests make the spawn fail here, so the arm below is the one they check.
    #[cfg(test)]
    if tests::NO_COMPILE_THREAD.get() {
        let error = std::io::Error::other("no thread in this test");
        return Err(NoCompileThread { shallow, error });
    }
    on_large_stack(&compile).map_err(|error| NoCompileThread { shallow, error })
}

/// A compilation that [`compile_guarded`] could not run on a thread with a large
/// stack.
struct NoCompileThread<T> {
    /// The result with `INLINE_DEPTH_LIMITS`, which the input nests deeper than.
    shallow: T,
    /// Why the thread did not start.
    error: std::io::Error,
}

impl<T> NoCompileThread<T> {
    /// The error each caller reports.
    fn message(&self) -> String {
        format!(
            "The input nests deeper than the compiler can handle on this thread, and a thread \
             with a larger stack could not be started: {}",
            self.error
        )
    }

    fn diagnostic(&self) -> OxcDiagnostic {
        OxcDiagnostic::error(self.message())
    }
}

/// For a function whose result has no place for an error.
impl<T> From<NoCompileThread<T>> for napi::Error {
    fn from(no_thread: NoCompileThread<T>) -> Self {
        Self::from_reason(no_thread.message())
    }
}

/// [`compile_guarded`] for a function that parses `source` itself.
///
/// # Errors
///
/// Also when the source nests deeper than the compiler allows.
fn read_guarded<T: Send>(source: &str, read: impl Fn() -> T + Sync) -> napi::Result<T> {
    compile_guarded(|| source_fits(source).then(&read))?
        .ok_or_else(|| napi::Error::from_reason(MAX_CALL_STACK_ERROR))
}

impl<O> NoCompileThread<Result<O, Vec<OxcDiagnostic>>> {
    /// A failed compilation: this error first, then those of the shallow one.
    fn into_failure(self) -> Result<O, Vec<OxcDiagnostic>> {
        let mut diagnostics = vec![self.diagnostic()];
        diagnostics.extend(self.shallow.err().unwrap_or_default());
        Err(diagnostics)
    }
}

/// Angular version for version-conditional behavior.
#[derive(Default, Clone)]
#[napi(object)]
pub struct AngularVersion {
    /// Major version number (e.g., 19 for Angular 19.0.0).
    pub major: u32,
    /// Minor version number (e.g., 0 for Angular 19.0.0).
    pub minor: u32,
    /// Patch version number (e.g., 0 for Angular 19.0.0).
    pub patch: u32,
    /// Prerelease tag without the leading dash (e.g., `"next.0"` or `"rc.1"`
    /// for Angular `22.3.0-next.0`). Omit for stable releases; unknown tags
    /// sort below `next`/`rc` prereleases of the same version.
    pub prerelease: Option<String>,
}

impl From<AngularVersion> for RustAngularVersion {
    fn from(v: AngularVersion) -> Self {
        let version = RustAngularVersion::new(v.major, v.minor, v.patch);
        match v.prerelease {
            Some(tag) => version.with_prerelease(RustPrerelease::parse(&tag)),
            None => version,
        }
    }
}

/// Browser versions, in the format of Lightning CSS's `targets`: the oldest
/// version of each browser to support, as `major << 16 | minor << 8 | patch`.
#[derive(Default)]
#[napi(object)]
pub struct StyleTargets {
    pub android: Option<u32>,
    pub chrome: Option<u32>,
    pub edge: Option<u32>,
    pub firefox: Option<u32>,
    pub ie: Option<u32>,
    #[napi(js_name = "ios_saf")]
    pub ios_saf: Option<u32>,
    pub opera: Option<u32>,
    pub safari: Option<u32>,
    pub samsung: Option<u32>,
}

impl From<StyleTargets> for StyleBrowsers {
    fn from(targets: StyleTargets) -> Self {
        Self {
            android: targets.android,
            chrome: targets.chrome,
            edge: targets.edge,
            firefox: targets.firefox,
            ie: targets.ie,
            ios_saf: targets.ios_saf,
            opera: targets.opera,
            safari: targets.safari,
            samsung: targets.samsung,
        }
    }
}

/// What minified styles are lowered for: `browsers`, and the features `include` and `exclude`.
fn style_targets(
    browsers: Option<StyleTargets>,
    include: Option<u32>,
    exclude: Option<u32>,
) -> RustStyleTargets {
    let features = |flags: Option<u32>| StyleFeatures::from_bits_truncate(flags.unwrap_or(0));
    RustStyleTargets {
        browsers: browsers.map(Into::into),
        include: features(include),
        exclude: features(exclude),
    }
}

/// Host bindings metadata for a component.
///
/// Contains property bindings, attribute bindings, and event listeners
/// extracted from the `host` property of a `@Component` decorator.
#[derive(Default, Clone)]
#[napi(object)]
pub struct HostMetadataInput {
    /// Host property bindings: `[[key, value], ...]`.
    /// Example: `[["[class.active]", "isActive"], ["[disabled]", "isDisabled"]]`
    pub properties: Option<Vec<Vec<String>>>,

    /// Host attribute bindings: `[[key, value], ...]`.
    /// Example: `[["role", "button"], ["aria-label", "Submit"]]`
    pub attributes: Option<Vec<Vec<String>>>,

    /// Host event listeners: `[[key, value], ...]`.
    /// Example: `[["(click)", "onClick()"], ["(keydown.enter)", "onEnter()"]]`
    pub listeners: Option<Vec<Vec<String>>>,

    /// Special attribute for static class binding.
    pub class_attr: Option<String>,

    /// Special attribute for static style binding.
    pub style_attr: Option<String>,
}

impl From<HostMetadataInput> for RustHostMetadataInput {
    fn from(h: HostMetadataInput) -> Self {
        Self {
            properties: h
                .properties
                .unwrap_or_default()
                .into_iter()
                .filter_map(|pair| {
                    if pair.len() >= 2 { Some((pair[0].clone(), pair[1].clone())) } else { None }
                })
                .collect(),
            attributes: h
                .attributes
                .unwrap_or_default()
                .into_iter()
                .filter_map(|pair| {
                    if pair.len() >= 2 { Some((pair[0].clone(), pair[1].clone())) } else { None }
                })
                .collect(),
            listeners: h
                .listeners
                .unwrap_or_default()
                .into_iter()
                .filter_map(|pair| {
                    if pair.len() >= 2 { Some((pair[0].clone(), pair[1].clone())) } else { None }
                })
                .collect(),
            class_attr: h.class_attr,
            style_attr: h.style_attr,
        }
    }
}

/// Options for transforming an Angular component.
#[derive(Default)]
#[napi(object, object_to_js = false)]
pub struct TransformOptions {
    /// Generate source maps.
    pub sourcemap: Option<bool>,

    /// Enable JIT (Just-In-Time) compilation mode.
    pub jit: Option<bool>,

    /// Enable HMR (Hot Module Replacement) support. The code is in the form of
    /// `angularVersion`. A component that this version can't update gets none
    /// (19.0.0, and before 19.1.2 a component with a shadow root).
    pub hmr: Option<bool>,

    /// With `hmr`, also compile each component's template on its own for the
    /// values of `templateUpdates`. When false, the values are empty strings
    /// and each template is compiled once. Defaults to true.
    pub hmr_template_code: Option<bool>,

    /// Enable advanced optimizations.
    pub advanced_optimizations: Option<bool>,

    /// i18n message ID strategy.
    ///
    /// When true (default), uses external message IDs (MSG_EXTERNAL_abc123$$SUFFIX).
    /// When false, uses file-based naming (MSG_SUFFIX_0).
    pub i18n_use_external_ids: Option<bool>,

    /// Angular core version for version-conditional behavior.
    ///
    /// When set, used to determine defaults like:
    /// - `standalone`: defaults to `false` for v18 and earlier, `true` for v19+
    ///
    /// For prerelease builds, also set `prerelease` on the version (e.g.
    /// `{ major: 22, minor: 3, patch: 0, prerelease: "next.0" }`).
    ///
    /// When not set, assumes latest Angular version (v19+ behavior).
    pub angular_version: Option<AngularVersion>,

    /// Override for the `legacyOptionalChaining` Angular compiler option
    /// (`angularCompilerOptions.legacyOptionalChaining` in `tsconfig.json`).
    ///
    /// Controls the safe-navigation operator (`?.`) in template expressions.
    /// When `true`, always emits the legacy `== null ? null` form; when `false`,
    /// emits native optional chaining (yielding `undefined`). When unset, the
    /// default is derived from `angularVersion` (legacy for < v22, modern for
    /// >= v22, legacy when the version is unknown).
    pub legacy_optional_chaining: Option<bool>,

    /// The `enableI18nLegacyMessageIdFormat` Angular compiler option
    /// (`angularCompilerOptions.enableI18nLegacyMessageIdFormat` in `tsconfig.json`).
    ///
    /// When `true`, `$localize` messages carry their legacy ids
    /// (`:@@custom␟<sha1>␟<decimal>:text`), for translation files keyed by legacy ids.
    /// Defaults to `false`, as in the `tsconfig.json` that `ng new` generates.
    #[napi(js_name = "enableI18nLegacyMessageIdFormat")]
    pub enable_i18n_legacy_message_id_format: Option<bool>,

    /// The `i18nPreserveWhitespaceForLegacyExtraction` Angular compiler option.
    ///
    /// When `false`, message ids do not change with insignificant whitespace in the template.
    /// Set it to the value that the translations were extracted with. Defaults to `true`.
    #[napi(js_name = "i18nPreserveWhitespaceForLegacyExtraction")]
    pub i18n_preserve_whitespace_for_legacy_extraction: Option<bool>,

    /// The `i18nNormalizeLineEndingsInICUs` Angular compiler option.
    ///
    /// When `true`, `\r\n` in the switch value of an ICU of a `templateUrl` file is read as `\n`,
    /// as everywhere else in a template, which changes the ids of the messages with such an ICU.
    /// Set it to the value that the translations were extracted with. Defaults to `false`.
    #[napi(js_name = "i18nNormalizeLineEndingsInICUs")]
    pub i18n_normalize_line_endings_in_icus: Option<bool>,

    /// The `externalRuntimeStyles` Angular compiler option, for a development server that serves
    /// the stylesheets itself.
    ///
    /// When `true`, the files of `styleUrl`, `styleUrls` and the template's stylesheet `<link>`s
    /// need no `resolvedResources`: the component names them, resolved against its file, in
    /// `ɵɵExternalStylesFeature`, and the runtime loads them. Inline styles stay in the
    /// component. Defaults to `false`.
    pub external_runtime_styles: Option<bool>,

    /// The `onlyExplicitDeferDependencyImports` Angular compiler option.
    ///
    /// When `true`, `@defer` loads only the classes of `deferredImports` with a dynamic
    /// `import()`, none of `imports`. Defaults to `false`.
    pub only_explicit_defer_dependency_imports: Option<bool>,

    /// The `forbidOrphanComponents` Angular compiler option
    /// (`angularCompilerOptions.forbidOrphanComponents` in `tsconfig.json`).
    ///
    /// When `true`, each component's `ɵsetClassDebugInfo` call gets
    /// `forbidOrphanRendering: true`, so in dev mode (with JIT support) the runtime
    /// throws NG0981 when a non-standalone component is rendered before its NgModule
    /// was loaded. Full compilation mode only. Defaults to `false`, as in ngtsc.
    pub forbid_orphan_components: Option<bool>,

    /// The `enableTemplateSourceLocations` Angular compiler option: end each
    /// template view with `ɵɵattachSourceLocations(path, [[slot, offset, line,
    /// column], ...])`, which writes a `data-ng-source-location` attribute on
    /// each element (in production too). Full compilation only, Angular 19.1+.
    ///
    /// Needs `rootDirs`: with no root, nothing is emitted. Defaults to `false`.
    pub enable_template_source_locations: Option<bool>,

    /// The `rootDirs` compiler option: the project roots that output paths are
    /// relative to, like ngtsc's `getProjectRelativePath`. Relative entries
    /// resolve against the working directory.
    ///
    /// When set, `ɵsetClassDebugInfo`'s `filePath` is relative to the first
    /// root that contains the file (and left out when none does), and so is the
    /// path in the component IDs of HMR. The names of `goog.getMsg` messages
    /// contain the shortest path relative to a root. When unset, all have the
    /// path given to the transform.
    pub root_dirs: Option<Vec<String>>,

    /// TypeScript's `ts.sys.useCaseSensitiveFileNames`. When `false` (macOS
    /// and Windows by default), the paths made relative to `rootDirs` are
    /// lowercased, like ngtsc does: `ɵsetClassDebugInfo`'s `filePath`, the
    /// `ɵɵattachSourceLocations` path and the component IDs of HMR. Defaults
    /// to `true`.
    pub use_case_sensitive_file_names: Option<bool>,

    /// The `strictInjectionParameters` Angular compiler option
    /// (`angularCompilerOptions.strictInjectionParameters` in `tsconfig.json`).
    ///
    /// When `true`, a concrete `@Injectable` whose constructor has a parameter
    /// with no DI token is an error (NG2003), unless its metadata sets
    /// `useValue`, `useExisting`, `useClass` or `useFactory`. When `false`, its
    /// factory throws at run time instead. It also makes a concrete
    /// `@Injectable`, `@Component` or `@Directive` that inherits such a
    /// constructor from a decorated base an error (NG2016). A base class
    /// declared in the same file is checked; one imported from another file
    /// is checked too when `resolveImportedValues` is on (followed through
    /// re-exports, barrels, default and namespace imports and `tsconfigPath`
    /// aliases, and its file is listed in `dependencies`), except a base in a
    /// `.d.ts` file or in `node_modules`. Not used in JIT mode. Defaults to `false`, as in ngtsc (`ng new`
    /// turns it on in `tsconfig.json`).
    pub strict_injection_parameters: Option<bool>,

    /// The `strictStandalone` Angular compiler option
    /// (`angularCompilerOptions.strictStandalone` in `tsconfig.json`).
    ///
    /// When `true`, a component, directive or pipe with `standalone: false` is
    /// an error (NG2023). Not used in JIT mode. Defaults to `false`, as in
    /// ngtsc.
    pub strict_standalone: Option<bool>,

    /// The `strictTemplates` Angular compiler option
    /// (`angularCompilerOptions.strictTemplates` in `tsconfig.json`).
    ///
    /// The compiler does not type-check templates. The option only tells
    /// whether ngtsc looks into an `<ng-template>` and the blocks of the control
    /// flow for a class of `deferredImports` that the template uses outside of
    /// `@defer` (NG8012, NG8013). Defaults to `true` since Angular 22 and to
    /// `false` before, as in ngtsc.
    pub strict_templates: Option<bool>,

    /// The `fullTemplateTypeCheck` Angular compiler option, which Angular 22
    /// removed (`angularCompilerOptions.fullTemplateTypeCheck` in
    /// `tsconfig.json`). Without `strictTemplates`, it does the same for these
    /// errors. Defaults to `false`.
    pub full_template_type_check: Option<bool>,

    /// TypeScript's `declaration` compiler option: whether the `.d.ts` of the
    /// file is written, with `dtsDeclarations`.
    ///
    /// In full mode, `static ngAcceptInputType_x` is `unknown` without it when
    /// the transform function of the input comes from a package: the compiler
    /// doesn't read the typings of the package then. Partial mode always reads
    /// them. Needs `resolveImportedValues`. Defaults to `false`.
    pub declaration: Option<bool>,

    /// The `compileNonExportedClasses` Angular compiler option
    /// (`angularCompilerOptions.compileNonExportedClasses` in `tsconfig.json`).
    ///
    /// When `false`, a class that the file doesn't export keeps its decorators
    /// and is not compiled, unless it is a standalone component, directive or
    /// pipe. Not used in JIT mode. Defaults to `true`, as in ngtsc.
    pub compile_non_exported_classes: Option<bool>,

    /// TypeScript's `importHelpers` compiler option.
    ///
    /// The helpers of lowered decorators (`__decorate`, `__param`,
    /// `__metadata`) are imported from `tslib` when `true`, else declared in
    /// each file. For the classes of JIT mode, and those with `jit: true`.
    /// Defaults to the value in the tsconfig (`tsconfigPath`, with
    /// `crossFileElision` or `resolveImportedValues`), else `false`, as in
    /// TypeScript.
    pub import_helpers: Option<bool>,

    /// TypeScript's `useDefineForClassFields` compiler option.
    ///
    /// For JIT mode, whose output is JavaScript: when `false`, a field's
    /// initializer runs in the constructor, after the parameter properties are
    /// assigned, and a field without one is dropped, as `tsc` does. Else fields
    /// stay class fields, whose initializers can't read a parameter property.
    /// AOT output is TypeScript: the transform that strips the types lowers its
    /// fields. For it, a derived class with fields gets the constructor `tsc`
    /// writes, by which Angular knows that the dependencies are those of the
    /// base class. With `emitDecoratorMetadata`, a class that is only for
    /// another package's decorator gets none: it would have a
    /// `design:paramtypes` of its own. Defaults to the value in the tsconfig (`tsconfigPath`, with
    /// `crossFileElision` or `resolveImportedValues`; without it there, whether
    /// its `target` is ES2022 or newer), else `true`.
    pub use_define_for_class_fields: Option<bool>,

    /// TypeScript's `experimentalDecorators` compiler option.
    ///
    /// When `false`, the decorators of other packages are those of JavaScript,
    /// which take other arguments than `__decorate` passes. As in ngtsc,
    /// TypeScript has to lower them: a file of JIT mode with such a decorator
    /// is TypeScript, not JavaScript, and it and a class with `jit: true` keep
    /// the decorators, except those of Angular on members and constructor
    /// parameters. AOT output keeps them in any case. Defaults to the value in
    /// the tsconfig (`tsconfigPath`, with `crossFileElision` or
    /// `resolveImportedValues`), else `true`.
    pub experimental_decorators: Option<bool>,

    // Component metadata fields for full compilation testing
    // These mirror Angular's @Component decorator options.
    /// Has no effect: the selector comes from the decorator.
    pub selector: Option<String>,

    /// Has no effect: whether a component is standalone comes from its decorator,
    /// else from `angularVersion` (true for v19+, false for v18-).
    pub standalone: Option<bool>,

    /// View encapsulation mode: "Emulated" | "None" | "ShadowDom" |
    /// "ExperimentalIsolatedShadowDom". Defaults to "Emulated".
    ///
    /// Only for `compileForHmr`. `transformAngularFile` reads it from the
    /// decorator, and `compileTemplate` compiles no styles.
    #[napi(ts_type = "'Emulated' | 'None' | 'ShadowDom' | 'ExperimentalIsolatedShadowDom'")]
    pub encapsulation: Option<OneOf<RustViewEncapsulation>>,

    /// Has no effect: the strategy comes from the decorator.
    #[napi(ts_type = "'OnPush' | 'Eager' | 'Default'")]
    pub change_detection: Option<OneOf<RustChangeDetectionStrategy>>,

    /// Project-wide `preserveWhitespaces` (`angularCompilerOptions`): the
    /// default for components whose decorator does not set it.
    /// Defaults to false if not specified.
    pub preserve_whitespaces: Option<bool>,

    /// Host bindings metadata for the component.
    /// Contains property bindings, attribute bindings, and event listeners.
    ///
    /// Only for `compileTemplate`. `transformAngularFile` reads it from the class.
    pub host: Option<HostMetadataInput>,

    /// Enable cross-file import elision analysis.
    ///
    /// When true, resolves imports to source files to check if exports are type-only.
    /// This improves import elision accuracy for compare tests.
    ///
    /// **Note**: This is intended for compare tests only. In production, bundlers
    /// handle import elision during tree-shaking.
    pub cross_file_elision: Option<bool>,

    /// Evaluate decorator metadata values imported from other files
    /// (`@Directive({inputs: INPUTS})`, `@Input(OPTS)`, ...), the way ngtsc's
    /// program-wide checker does.
    ///
    /// When true, exported `const` initializers resolve through re-exports and
    /// `export *` chains, and so does what a declaration file (`.d.ts`, of a
    /// package too) declares: `declare const X = 'a'`, `declare const X: 'a'`,
    /// enums. A value that can't be read gives ngtsc's error (`NG1010`). Without
    /// this option, metadata that needs a value of another file is an error. Read
    /// files outside `node_modules` appear in `TransformResult.dependencies`.
    ///
    /// Uses `baseDir`/`tsconfigPath` for module resolution.
    pub resolve_imported_values: Option<bool>,

    /// List the directives and pipes that a template uses in the definition of its component, as
    /// `ngc` and `ng build` do, so that a bundler can drop the others. The file of an NgModule sets
    /// those of the components that it declares in other files, and reads their templates from the
    /// disk: don't use this if you change templates before you compile them.
    ///
    /// Without it, the runtime finds them: all that `imports` names and the NgModules in it export
    /// stays in the bundle. A component still does with it when its `imports` can't be read, with
    /// a warning if it will miss something of a library.
    ///
    /// Only for full compilation without `hmr` and `jit`. Needs `resolveImportedValues`. The linker
    /// can have `omitNgModuleScope` then. Defaults to `false`.
    pub static_dependencies: Option<bool>,

    /// Base directory for module resolution.
    ///
    /// Used when `cross_file_elision` is enabled to resolve relative imports.
    pub base_dir: Option<String>,

    /// Path to tsconfig.json for path aliases.
    ///
    /// Used when `cross_file_elision` or `resolveImportedValues` is enabled
    /// to resolve `paths` aliases and `baseUrl` (and `customConditions`),
    /// and to read `lib` / `target` (whether the global `Iterator` has a
    /// value), following `extends`; under a tsconfig that lists `references`,
    /// the referenced project that includes the file is used. A tsconfig that
    /// can't be found, read or parsed is ignored. Its `emitDecoratorMetadata`
    /// applies to the classes of JIT mode and those with `jit: true`. Read once
    /// per process and again when one of its files changes.
    pub tsconfig_path: Option<String>,

    /// `fileReplacements`, as in `angular.json`: absolute path of a replaced
    /// file -> absolute path of the file that replaces it.
    ///
    /// When `resolveImportedValues` (or `crossFileElision`) reads another file
    /// and resolves a module to a replaced file, it reads the replacement
    /// instead: its values, its own imports and its `const enum`s. The
    /// replacement, not the original, is then listed in
    /// `TransformResult.dependencies`. One level only.
    #[napi(ts_type = "Record<string, string>")]
    pub file_replacements: Option<HashMap<String, String>>,

    /// Emit setClassMetadata() calls for TestBed support.
    ///
    /// When true, generates `ɵɵsetClassMetadata()` calls wrapped in a dev-mode guard
    /// (`(typeof ngDevMode === "undefined" || ngDevMode) && …`). Production bundles
    /// tree-shake the guarded call. Preserves original decorator information for
    /// TestBed's recompilation APIs.
    ///
    /// Default: true — matches `ngc`, which always emits class metadata.
    pub emit_class_metadata: Option<bool>,

    /// Have the runtime read the classes that `ɵsetClassMetadata()` and `ɵɵsetNgModuleScope()` name
    /// when it needs them. The arguments of the decorators are getters then
    /// (`get args() { return [...]; }`), and the lists of the scope functions.
    ///
    /// Set it when each file runs as a module of its own, as with a dev server, and when the
    /// runtime finds the directives and pipes of components (without `staticDependencies`). Else,
    /// two files that import each other can fail with `Cannot access 'X' before initialization`:
    /// a component and its NgModule, or a parent with `@ViewChild(Child)` and a child that injects
    /// it. `ngc` does not write it like this.
    ///
    /// No effect on partial compilation. Default: false
    pub lazy_class_references: Option<bool>,

    /// Minify final component styles before emitting them into `styles: [...]`.
    ///
    /// This runs after Angular style encapsulation, so it applies to the same
    /// final CSS strings that are embedded in generated component definitions.
    pub minify_component_styles: Option<bool>,

    /// The browsers minified component styles have to work in.
    ///
    /// The minifier lowers syntax they do not support. By default it uses the
    /// latest syntax, also where the CSS has an older equivalent
    /// (`max-width: 1px` becomes `width<=1px`).
    pub component_style_targets: Option<StyleTargets>,

    /// The features of Lightning CSS (its `Features` flags) that minified component styles are
    /// always lowered for, also when the browsers support them, like its option `include`.
    pub component_style_include: Option<u32>,

    /// The features of Lightning CSS (its `Features` flags) that minified component styles are
    /// never lowered for, like its option `exclude`: `1048576` keeps `light-dark()`.
    pub component_style_exclude: Option<u32>,

    /// Compilation mode: `"full"` (default) or `"partial"`.
    ///
    /// - `"full"` emits fully-resolved Ivy definitions (`ɵɵdefineComponent`,
    ///   `ɵɵdefineDirective`, …) — application builds.
    /// - `"partial"` emits partial declarations (`ɵɵngDeclareComponent`,
    ///   `ɵɵngDeclareDirective`, …) — library builds. Consumers run the
    ///   linker (also exposed by this package) to expand the declarations
    ///   into full Ivy form at their build time.
    #[napi(ts_type = "'full' | 'partial'")]
    pub compilation_mode: Option<OneOf<CompilationMode>>,

    /// Resolved import paths for host directives and other imports.
    ///
    /// Maps local identifier name (e.g., "AriaDisableDirective") to the resolved
    /// module path (e.g., "../a11y/aria-disable.directive").
    ///
    /// This is used to override barrel export paths with actual file paths.
    /// The build tool should resolve imports using TypeScript's module resolution
    /// and provide the actual file paths here.
    #[napi(ts_type = "Map<string, string>")]
    pub resolved_imports: Option<HashMap<String, String>>,
}

impl From<TransformOptions> for RustTransformOptions {
    #[cfg_attr(feature = "cross_file_elision", expect(clippy::needless_update))]
    fn from(options: TransformOptions) -> Self {
        Self {
            sourcemap: options.sourcemap.unwrap_or(false),
            jit: options.jit.unwrap_or(false),
            hmr: options.hmr.unwrap_or(false),
            hmr_template_code: options.hmr_template_code.unwrap_or(true),
            advanced_optimizations: options.advanced_optimizations.unwrap_or(false),
            i18n_use_external_ids: options.i18n_use_external_ids.unwrap_or(true),
            angular_version: options.angular_version.map(Into::into),
            legacy_optional_chaining: options.legacy_optional_chaining,
            enable_i18n_legacy_message_id_format: options
                .enable_i18n_legacy_message_id_format
                .unwrap_or(false),
            i18n_preserve_whitespace_for_legacy_extraction: options
                .i18n_preserve_whitespace_for_legacy_extraction
                .unwrap_or(true),
            i18n_normalize_line_endings_in_icus: options
                .i18n_normalize_line_endings_in_icus
                .unwrap_or(false),
            external_runtime_styles: options.external_runtime_styles.unwrap_or(false),
            only_explicit_defer_dependency_imports: options
                .only_explicit_defer_dependency_imports
                .unwrap_or(false),
            forbid_orphan_components: options.forbid_orphan_components.unwrap_or(false),
            enable_template_source_locations: options
                .enable_template_source_locations
                .unwrap_or(false),
            root_dirs: options.root_dirs,
            use_case_sensitive_file_names: options.use_case_sensitive_file_names.unwrap_or(true),
            strict_injection_parameters: options.strict_injection_parameters.unwrap_or(false),
            strict_standalone: options.strict_standalone.unwrap_or(false),
            strict_templates: options.strict_templates,
            full_template_type_check: options.full_template_type_check.unwrap_or(false),
            declaration: options.declaration.unwrap_or(false),
            compile_non_exported_classes: options.compile_non_exported_classes.unwrap_or(true),
            import_helpers: options.import_helpers,
            use_define_for_class_fields: options.use_define_for_class_fields,
            experimental_decorators: options.experimental_decorators,
            // Component metadata overrides
            selector: options.selector,
            standalone: options.standalone,
            encapsulation: options.encapsulation.map(|OneOf(encapsulation)| encapsulation),
            change_detection: options.change_detection.map(|OneOf(strategy)| strategy),
            preserve_whitespaces: options.preserve_whitespaces,
            host: options.host.map(Into::into),
            // Cross-file elision options (feature-gated in Rust, always available via NAPI)
            #[cfg(feature = "cross_file_elision")]
            cross_file_elision: options.cross_file_elision.unwrap_or(false),
            #[cfg(feature = "cross_file_elision")]
            resolve_imported_values: options.resolve_imported_values.unwrap_or(false),
            #[cfg(feature = "cross_file_elision")]
            static_dependencies: options.static_dependencies.unwrap_or(false),
            #[cfg(feature = "cross_file_elision")]
            base_dir: options.base_dir.map(std::path::PathBuf::from),
            #[cfg(feature = "cross_file_elision")]
            tsconfig_path: options.tsconfig_path.map(std::path::PathBuf::from),
            #[cfg(feature = "cross_file_elision")]
            file_replacements: options.file_replacements.map(|replacements| {
                replacements
                    .into_iter()
                    .map(|(from, to)| {
                        (std::path::PathBuf::from(from), std::path::PathBuf::from(to))
                    })
                    .collect()
            }),
            #[cfg(feature = "cross_file_elision")]
            module_cache: None,
            // Resolved imports for host directives
            resolved_imports: options.resolved_imports,
            // Class metadata for TestBed support
            emit_class_metadata: options.emit_class_metadata.unwrap_or(true),
            lazy_class_references: options.lazy_class_references.unwrap_or(false),
            minify_component_styles: options.minify_component_styles.unwrap_or(false),
            component_style_targets: Some(style_targets(
                options.component_style_targets,
                options.component_style_include,
                options.component_style_exclude,
            )),
            // In `resolvedResources` (see `convert_resources`)
            processed_styles: None,
            compilation_mode: options.compilation_mode.map_or_else(Default::default, |mode| mode.0),
            // Another crate of the workspace may turn the compiler's feature on without ours.
            ..Self::default()
        }
    }
}

/// The text a diagnostic's offsets point into.
#[derive(Clone, Copy)]
enum Source<'s> {
    /// A whole file (`.ts`, `.mjs`), which may start with a BOM.
    File(&'s str),
    /// A template string given on its own.
    Template(&'s str),
}

/// [`OxcError::from_diagnostics`], with each code frame header (`,-[file:L:C]`)
/// giving the line and column in the units `helpMessage` and `ngc` use, and with
/// an extract of a line longer than [`LONG_LINE`]. The time it takes is linear in
/// the source and the number of errors.
///
/// oxc_diagnostics prints the header column in UTF-8 bytes and ends lines only
/// at `\n`, `\r` and `\r\n`. TypeScript (so `ngc`, and our `helpMessage` through
/// [`line_and_column`]) counts the column in UTF-16 units and also ends lines at
/// U+2028 and U+2029. So each header line is read back into the byte offset the
/// renderer meant and printed again with [`line_and_column`]. The message, the
/// snippet and the carets are not changed. The label offsets, which are bytes in
/// oxc_diagnostics, are given in UTF-16 units: they index a JS string.
///
/// `source` is a whole file ([`Source::File`]: a leading BOM takes no column, as
/// TypeScript drops it) or a template string ([`Source::Template`]: it counts).
///
/// [`line_and_column`]: oxc_angular_compiler::line_and_column
fn js_errors(
    filename: &str,
    source: Source<'_>,
    diagnostics: impl IntoIterator<Item = OxcDiagnostic>,
) -> Vec<OxcError> {
    let diagnostics: Vec<OxcDiagnostic> = diagnostics.into_iter().collect();
    if diagnostics.is_empty() {
        return Vec::new();
    }
    let (source, lines) = match source {
        Source::File(text) => (text, LineIndex::of_file(text)),
        Source::Template(text) => (text, LineIndex::of_text(text)),
    };
    let mut errors: Vec<OxcError> = diagnostics.iter().map(OxcError::from).collect();
    let line_starts = renderer_line_starts(source);
    let extracts: Vec<Option<LineExtract>> = diagnostics
        .iter()
        .map(|diagnostic| LineExtract::of_diagnostic(diagnostic, source, &line_starts))
        .collect();
    let mut whole_line = Vec::with_capacity(diagnostics.len());
    let mut frames: Vec<Option<String>> = Vec::with_capacity(diagnostics.len());
    for (diagnostic, extract) in diagnostics.into_iter().zip(&extracts) {
        frames.push(extract.as_ref().map(|extract| extract.render(filename, diagnostic.clone())));
        if extract.is_none() {
            whole_line.push(diagnostic);
        }
    }
    let mut whole_line = render_codeframes(filename, source, whole_line).into_iter();
    for ((error, frame), extract) in errors.iter_mut().zip(frames).zip(&extracts) {
        let frame = frame.or_else(|| whole_line.next()).unwrap_or_default();
        let label_starts: Vec<u32> = error.labels.iter().map(|label| label.start).collect();
        let offset_of = |line, column| match extract {
            Some(extract) => extract.source_offset(line, column),
            None => renderer_offset(source, &line_starts, &label_starts, line, column),
        };
        error.codeframe = Some(if frame.contains(",-[") {
            fix_codeframe_headers(&frame, filename, offset_of, &lines)
        } else {
            frame
        });
    }
    label_offsets_to_utf16(&mut errors, source);
    errors
}

/// The style of [`OxcDiagnostic::render_with_source_code`].
fn codeframe_renderer() -> GraphicalReportHandler {
    GraphicalReportHandler::new_themed(GraphicalTheme::none()).with_width(80).with_links(false)
}

/// What [`OxcDiagnostic::render_with_source_code`] gives for each of `diagnostics`, but the
/// source is read once for all of them.
fn render_codeframes(filename: &str, source: &str, diagnostics: Vec<OxcDiagnostic>) -> Vec<String> {
    let source = NamedSource::new(filename, source);
    let diagnostics: Vec<_> =
        diagnostics.into_iter().map(|diagnostic| diagnostic.with_source_code(&source)).collect();
    let renderer = codeframe_renderer();
    let mut frames: Vec<String> = Vec::with_capacity(diagnostics.len());
    while frames.len() < diagnostics.len() {
        let rest = diagnostics[frames.len()..].iter().map(|diagnostic| &**diagnostic as _);
        let rendered = renderer.render_reports_until(rest, &mut |_, frame| {
            frames.push(frame.to_string());
            true
        });
        // It stops at a label outside of the source, where a single report is cut short.
        if rendered.is_err() {
            let mut frame = String::new();
            let _ = renderer.render_report(&mut frame, &*diagnostics[frames.len()]);
            frames.push(frame);
        }
    }
    frames
}

/// The length in bytes from which a line is not shown as a whole in a code frame. Many errors
/// in a template of a single line would otherwise each repeat all of it.
const LONG_LINE: usize = 1000;

/// The bytes a [`LineExtract`] shows before and after the label.
const EXTRACT_CONTEXT: usize = 200;

/// The part of a long line around a label, as the source to render the code frame with.
struct LineExtract {
    /// The extract in the place of its line, with the lines around it.
    text: String,
    /// The label in `text`.
    label: Span,
    /// The 0-based line.
    line: usize,
    /// The offset in the source of the first column of the line in `text`. It is less than 0
    /// by the ellipsis if the extract starts there.
    line_offset: i64,
}

impl LineExtract {
    /// The extract for a diagnostic with a single label, on a single line longer than
    /// [`LONG_LINE`].
    fn of_diagnostic(
        diagnostic: &OxcDiagnostic,
        source: &str,
        line_starts: &[usize],
    ) -> Option<Self> {
        let [label] = diagnostic.labels.as_slice() else { return None };
        let start = label.offset() as usize;
        let end = start + label.len() as usize;
        let line = line_starts.partition_point(|line_start| *line_start <= start) - 1;
        let line_range = |line: usize| -> Option<(usize, usize)> {
            let start = *line_starts.get(line)?;
            let end = line_starts.get(line + 1).copied().unwrap_or(source.len());
            Some((start, start + source[start..end].trim_end_matches(['\r', '\n']).len()))
        };
        let (line_start, line_end) = line_range(line)?;
        if line_end - line_start <= LONG_LINE || end > line_end {
            return None;
        }
        let end = floor_char_boundary(source, end.min(start + LONG_LINE));
        let from = floor_char_boundary(source, start.saturating_sub(EXTRACT_CONTEXT));
        let from = from.max(line_start);
        let to = floor_char_boundary(source, (end + EXTRACT_CONTEXT).min(line_end));

        let mut text = "\n".repeat(line.saturating_sub(1));
        // The start of a line around it.
        let push_context = |text: &mut String, line: usize| {
            let Some((start, end)) = line_range(line) else { return };
            text.push_str(&source[start..floor_char_boundary(source, end.min(start + LONG_LINE))]);
        };
        if let Some(previous) = line.checked_sub(1) {
            push_context(&mut text, previous);
            text.push('\n');
        }
        let text_line_start = text.len();
        if from > line_start {
            text.push('…');
        }
        let label_start = text.len() + (start - from);
        let line_offset = from as i64 - (text.len() - text_line_start) as i64;
        text.push_str(&source[from..to]);
        if to < line_end {
            text.push('…');
        }
        text.push('\n');
        push_context(&mut text, line + 1);
        let label = Span::new(label_start as u32, (label_start + end - start) as u32);
        Some(Self { text, label, line, line_offset })
    }

    fn render(&self, filename: &str, mut diagnostic: OxcDiagnostic) -> String {
        let text = diagnostic.labels.first().and_then(|label| label.label()).map(str::to_string);
        diagnostic.labels.clear();
        diagnostic
            .with_label(LabeledSpan::new_with_span(text, self.label))
            .render_with_source_code(NamedSource::new(filename, self.text.as_str()))
    }

    /// The offset in the source of a 1-based line and column (in bytes) of the extract.
    fn source_offset(&self, line: usize, column: usize) -> Option<u32> {
        let offset = self.line_offset + i64::try_from(column).ok()? - 1;
        (line == self.line + 1).then(|| u32::try_from(offset).ok()).flatten()
    }
}

/// `offset`, or the start of the character of `text` it is in.
fn floor_char_boundary(text: &str, mut offset: usize) -> usize {
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// Turns the label offsets of `errors` from UTF-8 bytes of `source` into UTF-16
/// units, in one pass over `source`. Both are the same in ASCII.
fn label_offsets_to_utf16(errors: &mut [OxcError], source: &str) {
    if errors.iter().all(|error| error.labels.is_empty()) || source.is_ascii() {
        return;
    }
    let labels = errors.iter_mut().flat_map(|error| &mut error.labels);
    let mut offsets: Vec<&mut u32> =
        labels.flat_map(|label| [&mut label.start, &mut label.end]).collect();
    offsets.sort_unstable_by_key(|offset| **offset);
    let (mut byte, mut units) = (0, 0);
    for offset in offsets {
        let mut end = (*offset as usize).min(source.len());
        while !source.is_char_boundary(end) {
            end -= 1;
        }
        units += source[byte..end].chars().map(char::len_utf16).sum::<usize>();
        byte = end;
        *offset = u32::try_from(units).unwrap_or(*offset);
    }
}

/// The byte offset where each line of `source` starts, with lines split the
/// way oxc_diagnostics splits them: at `\n`, a lone `\r`, or `\r\n`.
fn renderer_line_starts(source: &str) -> Vec<usize> {
    let bytes = source.as_bytes();
    let mut starts = vec![0];
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => i += 2,
            b'\r' | b'\n' => i += 1,
            _ => {
                i += 1;
                continue;
            }
        }
        starts.push(i);
    }
    starts
}

/// Rewrites every header line of `frame` on its own, in one pass, so a header
/// already fixed is never matched again. Other lines are kept as they are.
/// `offset_of` gives the offset in the source that a line and column of the
/// renderer stand for.
fn fix_codeframe_headers(
    frame: &str,
    filename: &str,
    offset_of: impl Fn(usize, usize) -> Option<u32>,
    lines: &LineIndex<'_>,
) -> String {
    let mut out = String::with_capacity(frame.len());
    for line in frame.split_inclusive('\n') {
        let fixed = parse_codeframe_header(line, filename).and_then(|(prefix, l, c)| {
            let (new_line, new_column) = lines.line_and_column(offset_of(l, c)?);
            Some(format!("{prefix}{new_line}:{new_column}]\n"))
        });
        out.push_str(fixed.as_deref().unwrap_or(line));
    }
    out
}

/// Reads a header line `   ,-[{filename}:{line}:{column}]\n`, returning the
/// text up to the line number and the renderer's 1-based line and column.
/// `line:column` is split off from the right, so a name holding `:` (such as
/// `C:\app\cut.ts`) still works.
fn parse_codeframe_header<'a>(line: &'a str, filename: &str) -> Option<(&'a str, usize, usize)> {
    let body = line.strip_suffix("]\n")?;
    let (head, column) = body.rsplit_once(':')?;
    let (head, line_number) = head.rsplit_once(':')?;
    let name_start = head.strip_suffix(filename)?;
    if name_start.trim_start_matches(' ') != ",-[" {
        return None;
    }
    let number = |text: &str| {
        if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        text.parse::<usize>().ok()
    };
    Some((&line[..=head.len()], number(line_number)?, number(column)?))
}

/// The byte offset the renderer printed as 1-based `(line, column)`, or `None`
/// when that position is not in `source`. It is snapped down to a char
/// boundary.
fn renderer_offset(
    source: &str,
    line_starts: &[usize],
    label_starts: &[u32],
    line: usize,
    column: usize,
) -> Option<u32> {
    let start = *line_starts.get(line.checked_sub(1)?)?;
    let mut offset = start.checked_add(column.checked_sub(1)?)?;
    let line_end = line_starts.get(line).map_or(source.len(), |next| next - 1);
    if offset > line_end {
        return None;
    }
    while !source.is_char_boundary(offset) {
        offset -= 1;
    }
    // The renderer moves a label that starts on the LF of a CRLF back to the
    // CR. If a label starts on that LF (and none on the CR), use the LF, which
    // `line_and_column` counts one column further on, as TypeScript does.
    let bytes = source.as_bytes();
    if bytes.get(offset) == Some(&b'\r') && bytes.get(offset + 1) == Some(&b'\n') {
        let cr = u32::try_from(offset).ok()?;
        if !label_starts.contains(&cr)
            && cr.checked_add(1).is_some_and(|lf| label_starts.contains(&lf))
        {
            offset += 1;
        }
    }
    u32::try_from(offset).ok()
}

/// Result of compiling an Angular template.
#[derive(Default)]
#[napi(object)]
pub struct TemplateCompileResult {
    /// The compiled template function as JavaScript code.
    pub code: String,

    /// Source map (if sourcemap option was enabled).
    pub map: Option<String>,

    /// Compilation errors.
    pub errors: Vec<OxcError>,
}

/// A `.d.ts` type declaration for an Angular class.
///
/// Contains the class name and the static member declarations
/// that should be injected into the corresponding `.d.ts` class body.
#[derive(Default)]
#[napi(object)]
pub struct DtsDeclaration {
    /// The name of the class; dotted (`NS.App`) for a `namespace` member.
    pub class_name: String,
    /// The static member declarations to add to the class body in `.d.ts`.
    /// Newline-separated `static` property declarations.
    pub members: String,
    /// Module specifier for every namespace alias the members reference
    /// (alias → specifier, `@angular/core` included). Consumers must emit
    /// `import * as <alias> from "<specifier>"` for each — or rewrite the
    /// member heads to their own canonical aliases.
    #[napi(ts_type = "Record<string, string>")]
    pub namespace_imports: IndexMap<String, String>,
}

/// Result of transforming an Angular file.
#[derive(Default)]
#[napi(object)]
pub struct TransformResult {
    /// The transformed code.
    pub code: String,

    /// Source map (if sourcemap option was enabled).
    pub map: Option<String>,

    /// Files this file depends on (for watch mode).
    pub dependencies: Vec<String>,

    /// Template updates for HMR (component_id → compiled_template).
    #[napi(ts_type = "Map<string, string>")]
    pub template_updates: IndexMap<String, String>,

    /// Style updates for HMR (component_id → styles).
    #[napi(ts_type = "Map<string, string[]>")]
    pub style_updates: IndexMap<String, Vec<String>>,

    /// For HMR: each compiled component's `@Component` decorator callee as
    /// written (component_id → `Component`, `Cmp`, `ng.Component`, ...).
    ///
    /// @deprecated Kept for existing callers; the bundled Vite plugin no
    /// longer reads it. Use `hmrFingerprint` to decide between an HMR update
    /// and a full reload.
    #[napi(ts_type = "Record<string, string>")]
    pub component_decorators: IndexMap<String, String>,

    /// For HMR (`hmr: true`): the fingerprint of the source with the templates
    /// and styles of the compiled components left out.
    /// Compare it with `componentHmrFingerprint(newSource, filename,
    /// compiledClassNames).fingerprint` after an edit: equal means only those
    /// changed, so HMR updates are enough.
    pub hmr_fingerprint: Option<String>,

    /// For HMR (`hmr: true`): whether a component of the file has no HMR code,
    /// because the Angular version can't update it, it is a partial declaration,
    /// or its place in the file has no room for it. A new template or stylesheet
    /// of the file may be for this component, which takes a reload of the page.
    pub has_component_without_hmr: bool,

    /// For HMR (`hmr: true`): the compiled components, in source order.
    pub hmr_components: Vec<HmrComponent>,

    /// Compilation errors.
    pub errors: Vec<OxcError>,

    /// Compilation warnings.
    pub warnings: Vec<OxcError>,

    /// The `href` of each stylesheet `<link>` in a compiled template that was
    /// not in `resolvedResources.styles`, as written.
    ///
    /// ngtsc loads these like `styleUrls`, relative to the component file, but
    /// they are only known once the template is parsed. A build tool can read
    /// them, add them to `resolvedResources.styles` and transform again. Each
    /// one also has an error NG2008 ("Could not find stylesheet file") in
    /// `errors` (one per component that links it).
    pub missing_link_urls: Vec<String>,

    /// The inline styles that `resolvedResources.processedStyles` does not
    /// have. They are compiled as written. Empty without that option.
    pub unprocessed_styles: Vec<InlineStyle>,

    /// `.d.ts` type declarations for Angular classes.
    ///
    /// Each entry contains the class name and the static member declarations
    /// that should be injected into the corresponding `.d.ts` class body.
    /// This enables library builds to include proper Ivy type declarations
    /// for template type-checking by consumers.
    ///
    /// The declarations reference `@angular/core` through the same
    /// namespace alias the JS emit used — `i0` uniquified (`i0_1`, …)
    /// against every identifier in the original `.ts` file, matching
    /// upstream's declaration `ImportManager`, which never reuses an
    /// existing import. Consumers must ensure their `.d.ts` files include
    /// a matching `import * as <ns> from "@angular/core";` — the alias can
    /// be read back from the member text (`<ns>.ɵɵ…Declaration`).
    pub dts_declarations: Vec<DtsDeclaration>,
}

/// One class's `.d.ts` declarations for [`inject_dts_declarations`].
#[derive(Default)]
#[napi(object)]
pub struct DtsInjectDeclaration {
    /// The class the members belong to; dotted (`NS.App`) for a class of a
    /// `namespace`.
    pub class_name: String,
    /// Newline-separated `static …;` member declarations.
    pub members: String,
    /// alias → module specifier for every namespace the members reference.
    #[napi(ts_type = "Record<string, string>")]
    pub namespace_imports: Option<HashMap<String, String>>,
    /// The source module the declaration was compiled from; used to resolve
    /// relative specifiers in `namespace_imports` for identity.
    pub source_file: Option<String>,
}

/// Inject Ivy `.d.ts` member declarations into an emitted declaration file.
///
/// Splices each declaration's `static` members into the matching class body
/// and emits the namespace imports they reference, canonicalized one alias
/// per module identity. See `dts_inject` in `oxc_angular_compiler` for the
/// full contract.
///
/// # Errors
///
/// Throws when the source nests too deep for the calling thread and a thread with a
/// larger stack could not be started.
#[napi]
pub fn inject_dts_declarations(
    source: String,
    declarations: Vec<DtsInjectDeclaration>,
) -> napi::Result<String> {
    let declarations = to_core_dts_declarations(declarations);
    Ok(compile_guarded(|| oxc_angular_compiler::inject_dts_declarations(&source, &declarations))?)
}

fn to_core_dts_declarations(
    declarations: Vec<DtsInjectDeclaration>,
) -> Vec<oxc_angular_compiler::DtsInjectDeclaration> {
    declarations
        .into_iter()
        .map(|d| oxc_angular_compiler::DtsInjectDeclaration {
            class_name: d.class_name,
            members: d.members,
            namespace_imports: d.namespace_imports.unwrap_or_default().into_iter().collect(),
            source_file: d.source_file,
        })
        .collect()
}

/// The result of [`inject_dts_declarations_with_map`] and
/// [`inject_dts_declarations_with_identity_map`].
#[napi(object)]
pub struct DtsInjectResult {
    /// The `.d.ts` with the members and imports injected.
    pub code: String,
    /// The source map `mappings` for `code`, if any.
    pub mappings: Option<String>,
}

/// [`inject_dts_declarations`], and also shift the `mappings` of the file's
/// existing declaration map to fit the new code. Original tokens keep their
/// mapping, injected text is unmapped. Nothing injected gives `mappings`
/// back as is; bad VLQ gives no `mappings`.
///
/// # Errors
///
/// Throws when the source nests too deep for the calling thread and a thread with a
/// larger stack could not be started.
#[napi]
pub fn inject_dts_declarations_with_map(
    source: String,
    declarations: Vec<DtsInjectDeclaration>,
    mappings: Option<String>,
) -> napi::Result<DtsInjectResult> {
    let declarations = to_core_dts_declarations(declarations);
    let result = compile_guarded(|| {
        oxc_angular_compiler::inject_dts_declarations_with_map(
            &source,
            &declarations,
            mappings.as_deref(),
        )
    })?;
    Ok(DtsInjectResult { code: result.code, mappings: result.mappings })
}

/// [`inject_dts_declarations`], plus `mappings` from the new code back to
/// `source` (source index 0), e.g. for a bundler `transform` hook. Injected
/// text is unmapped. Nothing injected gives no `mappings`.
///
/// # Errors
///
/// Throws when the source nests too deep for the calling thread and a thread with a
/// larger stack could not be started.
#[napi]
pub fn inject_dts_declarations_with_identity_map(
    source: String,
    declarations: Vec<DtsInjectDeclaration>,
) -> napi::Result<DtsInjectResult> {
    let declarations = to_core_dts_declarations(declarations);
    let result = compile_guarded(|| {
        oxc_angular_compiler::inject_dts_declarations_with_identity_map(&source, &declarations)
    })?;
    Ok(DtsInjectResult { code: result.code, mappings: result.mappings })
}

/// Compile an Angular template to JavaScript.
///
/// This compiles a template string to a template function that can be
/// used in Angular's component definition.
///
/// # Arguments
///
/// * `template` - The template HTML string
/// * `component_name` - The name of the component class
/// * `file_path` - The path to the component file (for error messages)
///
/// # Returns
///
/// A `TemplateCompileResult` containing the compiled code or errors.
pub fn compile_template_sync(
    template: String,
    component_name: String,
    file_path: String,
    options: Option<TransformOptions>,
) -> TemplateCompileResult {
    let opts: RustTransformOptions = options.unwrap_or_default().into();

    match compile_guarded(|| {
        compile_template_to_js_with_options(
            &Allocator::default(),
            &template,
            &component_name,
            &file_path,
            &opts,
        )
    })
    .unwrap_or_else(NoCompileThread::into_failure)
    {
        Ok(output) => {
            // Convert source map to JSON string if present
            let map = output.map.map(|m| m.to_json_string());
            TemplateCompileResult { code: output.code, map, errors: vec![] }
        }
        Err(diagnostics) => TemplateCompileResult {
            code: String::new(),
            map: None,
            errors: js_errors(&file_path, Source::Template(&template), diagnostics),
        },
    }
}

/// Async task for template compilation.
pub struct CompileTemplateTask {
    template: String,
    component_name: String,
    file_path: String,
    options: TransformOptions,
}

#[napi]
impl Task for CompileTemplateTask {
    type JsValue = TemplateCompileResult;
    type Output = TemplateCompileResult;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        Ok(compile_template_sync(
            self.template.clone(),
            self.component_name.clone(),
            self.file_path.clone(),
            Some(std::mem::take(&mut self.options)),
        ))
    }

    fn resolve(&mut self, _: napi::Env, result: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(result)
    }
}

/// Compile an Angular template to JavaScript (async).
///
/// Runs on a worker thread.
#[napi]
pub fn compile_template(
    template: String,
    component_name: String,
    file_path: String,
    options: Option<TransformOptions>,
) -> AsyncTask<CompileTemplateTask> {
    AsyncTask::new(CompileTemplateTask {
        template,
        component_name,
        file_path,
        options: options.unwrap_or_default(),
    })
}

/// Generate an HMR update module for a component.
///
/// This generates a JavaScript module that can be dynamically imported
/// during HMR to update a component's template and styles.
///
/// This knows only what it is given: the generated module replaces `template`
/// and `consts`, but `decls`, `vars` and `ngContentSelectors` stay as the live
/// definition has them, so it is only correct when the new template needs the
/// same ones. For a template that changes them, use `compileForHmrSync`, which
/// compiles the template and writes every field it decides.
///
/// # Arguments
///
/// * `component_id` - The component ID (path@ClassName)
/// * `template_js` - The compiled template function as JavaScript, or an empty
///   string for a styles-only update
/// * `styles` - The component's CSS styles, or `None` when unknown. An empty
///   array is definitive and emits `styles: []`, clearing the old styles.
/// * `declarations_js` - Optional constant declarations the template references
/// * `consts_js` - The new template's consts array as JavaScript. When
///   `template_js` is given, `None` emits `consts: null`, clearing the old
///   template's consts.
/// * `angular_version` - The version of `@angular/core` that calls the module
///   (default: the latest)
///
/// # Returns
///
/// JavaScript code for the HMR update module.
#[napi]
pub fn generate_hmr_module(
    component_id: String,
    template_js: String,
    styles: Option<Vec<String>>,
    declarations_js: Option<String>,
    consts_js: Option<String>,
    angular_version: Option<AngularVersion>,
) -> String {
    generate_hmr_update_module_from_js(
        &component_id,
        &template_js,
        styles.as_deref(),
        declarations_js.as_deref(),
        consts_js.as_deref(),
        HmrForm::of(angular_version.map(Into::into)).unwrap_or_default(),
    )
}

/// Generate a style update module for HMR.
///
/// This generates a JavaScript module that exports updated styles
/// for a component.
///
/// # Arguments
///
/// * `component_id` - The component ID (path@ClassName)
/// * `styles` - Array of CSS styles
///
/// # Returns
///
/// JavaScript code for the style update module.
#[napi]
pub fn generate_style_module(component_id: String, styles: Vec<String>) -> String {
    generate_style_update_module(&component_id, &styles)
}

/// Transform a template and generate HMR module in one step.
///
/// This is a convenience function that combines template compilation
/// and HMR module generation.
///
/// # Arguments
///
/// * `template` - The template HTML string
/// * `component_name` - The name of the component class
/// * `file_path` - The path to the component file
/// * `styles` - The component's CSS styles, or `None` when the caller cannot
///   tell. `Some` is a definitive answer — an EMPTY array means "this component
///   has no styles" and makes the generated module emit `styles: []`, clearing
///   whatever it had. `None` omits the key, so the module's `...ɵcmp` spread
///   keeps the previous styles.
///
/// # Returns
///
/// A tuple of (hmr_module_code, component_id) or errors.
///
/// @deprecated Compiles the template alone, with only the options passed
/// here: no file path for i18n message names or error locations, and the
/// caller has to find the template, styles and `preserveWhitespaces` itself.
/// Use `compileComponentHmrUpdate`, which compiles the update from the
/// component's source with the transform's options.
#[napi]
pub fn compile_for_hmr_sync(
    template: String,
    component_name: String,
    file_path: String,
    styles: Option<Vec<String>>,
    options: Option<TransformOptions>,
) -> HmrCompileResult {
    let opts: RustTransformOptions = options.unwrap_or_default().into();

    // Generate component ID
    let component_id = format!("{file_path}@{component_name}");

    // Apply style encapsulation. Angular uses %COMP% as a placeholder that the
    // runtime replaces with the component ID. Only Emulated encapsulation shims
    // selectors; None and ShadowDom styles are served as written (the caller
    // passes the component's encapsulation through `options.encapsulation`).
    let emulate = opts.encapsulation.unwrap_or_default() == RustViewEncapsulation::Emulated;

    // Compile template for HMR (returns template function, declarations, and
    // template styles), and scope the styles in the same guarded run: nested CSS
    // rules recurse too.
    match compile_guarded(|| {
        compile_template_for_hmr(
            &Allocator::default(),
            &template,
            &component_name,
            &file_path,
            &opts,
        )
        .map(|mut output| {
            // Merge external styles with styles extracted from template <style> tags
            let mut all_styles: Vec<String> = styles.clone().unwrap_or_default();
            all_styles.append(&mut output.styles);
            let encapsulated: Vec<String> = all_styles
                .iter()
                .map(|style| {
                    oxc_angular_compiler::styles::finalize_component_style(
                        style,
                        emulate,
                        "_ngcontent-%COMP%",
                        "_nghost-%COMP%",
                        opts.minify_component_styles,
                        opts.component_style_targets,
                        opts.angular_version,
                    )
                })
                .filter(|style| !style.trim().is_empty())
                .collect();
            (output, encapsulated)
        })
    })
    .unwrap_or_else(NoCompileThread::into_failure)
    {
        Ok((output, encapsulated)) => {
            let template_js = output.template_js;
            let declarations_js = if output.declarations_js.is_empty() {
                None
            } else {
                Some(output.declarations_js.as_str())
            };

            // The caller's `Option` carries whether it KNOWS the answer, and
            // that has to survive to the generated module: `Some` (even
            // `Some([])`) is definitive, so the module emits `styles: [...]`
            // and clears whatever the component had; `None` is "unknown", so
            // the module omits the key and the spread keeps the old value.
            // Collapsing an empty-but-definitive answer to `None` here is what
            // left a component's last stylesheet applied after HMR.
            let caller_is_definitive = styles.is_some();

            // Emit the array when it is an answer: the caller was definitive,
            // or the template's own <style> tags produced content.
            let encapsulated_styles: Option<Vec<String>> =
                if caller_is_definitive || !encapsulated.is_empty() {
                    Some(encapsulated)
                } else {
                    None
                };

            // Generate the HMR module from everything the new template decided
            let encapsulation = opts.encapsulation.unwrap_or_default();
            let form = HmrForm::of_component(opts.angular_version, encapsulation);
            let hmr_module = form.map_or_else(String::new, |form| {
                generate_hmr_update_module(&HmrUpdateModuleOptions {
                    component_id: &component_id,
                    class_name: &component_name,
                    template: Some(HmrTemplateFields {
                        template_js: &template_js,
                        decls: output.decls,
                        vars: output.vars,
                        consts_js: output.consts_js.as_deref(),
                        ng_content_selectors_js: output.ng_content_selectors_js.as_deref(),
                        animations_feature: output.animations_feature,
                    }),
                    styles: encapsulated_styles.as_deref(),
                    emulated_encapsulation: emulate,
                    declarations_js,
                    form,
                })
            });

            HmrCompileResult {
                hmr_module,
                component_id,
                template_js,
                template_style_urls: output.style_urls,
                // Non-fatal pipeline diagnostics (warnings, advice) — the
                // update module was still generated. Errors come back through
                // the `Err` arm instead.
                errors: js_errors(&file_path, Source::Template(&template), output.diagnostics),
            }
        }
        Err(diagnostics) => HmrCompileResult {
            hmr_module: String::new(),
            component_id,
            template_js: String::new(),
            template_style_urls: Vec::new(),
            errors: js_errors(&file_path, Source::Template(&template), diagnostics),
        },
    }
}

/// Result of compiling for HMR.
#[derive(Default)]
#[napi(object)]
pub struct HmrCompileResult {
    /// The complete HMR update module code. Empty when compiling failed (see
    /// `errors`) and when the Angular version can't update the component.
    pub hmr_module: String,

    /// The component ID (path@ClassName).
    pub component_id: String,

    /// The compiled template function as JavaScript.
    pub template_js: String,

    /// The `href` of each stylesheet `<link>` in the template, as written.
    ///
    /// The full transform compiles their contents into the component's styles
    /// (after the decorator's `styleUrls`), so the caller reads them the same
    /// way and compiles again with them in `styles`. `styles` is never
    /// changed here: only the caller can read files.
    pub template_style_urls: Vec<String>,

    /// Compilation errors.
    pub errors: Vec<OxcError>,
}

/// Async task for HMR compilation.
pub struct CompileForHmrTask {
    template: String,
    component_name: String,
    file_path: String,
    styles: Option<Vec<String>>,
    options: TransformOptions,
}

#[napi]
impl Task for CompileForHmrTask {
    type JsValue = HmrCompileResult;
    type Output = HmrCompileResult;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        Ok(compile_for_hmr_sync(
            self.template.clone(),
            self.component_name.clone(),
            self.file_path.clone(),
            self.styles.clone(),
            Some(std::mem::take(&mut self.options)),
        ))
    }

    fn resolve(&mut self, _: napi::Env, result: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(result)
    }
}

/// Compile for HMR (async).
///
/// This is the async version of `compileForHmrSync`.
///
/// @deprecated Use `compileComponentHmrUpdate`; see `compileForHmrSync`.
#[napi]
pub fn compile_for_hmr(
    template: String,
    component_name: String,
    file_path: String,
    styles: Option<Vec<String>>,
    options: Option<TransformOptions>,
) -> AsyncTask<CompileForHmrTask> {
    AsyncTask::new(CompileForHmrTask {
        template,
        component_name,
        file_path,
        styles,
        options: options.unwrap_or_default(),
    })
}

/// What `compileComponentHmrUpdate` needs besides the source and options.
#[derive(Default)]
#[napi(object)]
pub struct ComponentHmrUpdateOptions {
    /// `TransformResult.hmrFingerprint` of the source the running component
    /// was compiled from. When this source has another fingerprint (another
    /// plugin rewrote the module, say), styles that come out empty are not
    /// trusted to clear the live ones.
    pub source_fingerprint: Option<String>,

    /// The class names that fingerprint was taken for: the components the
    /// transform compiled in the file. Defaults to `className` alone.
    pub compiled_class_names: Option<Vec<String>>,
}

/// An HMR update for one component.
#[derive(Default)]
#[napi(object)]
pub struct ComponentHmrUpdateResult {
    /// The update module, or an empty string when there is nothing to send:
    /// the class is not a compiled `@Component`, its `templateUrl` is empty or
    /// missing from the resources (see `missingTemplateUrl`),
    /// compiling failed (see `errors`), or the Angular version can't update
    /// it (19.0.0, and before 19.1.2 a component with a shadow root).
    pub hmr_module: String,

    /// The component ID (path@ClassName).
    pub component_id: String,

    /// The template function the module installs, as emitted in the ɵcmp.
    pub template_js: String,

    /// The styles the module installs, as emitted in the ɵcmp, or `null` when
    /// they are not known and the module keeps the live ones.
    pub styles: Option<Vec<String>>,

    /// The class's `templateUrl`, as written.
    pub template_url: Option<String>,

    /// The class's `styleUrl` / `styleUrls` entries, as written.
    pub style_urls: Vec<String>,

    /// The `href` of each stylesheet `<link>` in the template, as written.
    pub template_style_urls: Vec<String>,

    /// The `templateUrl` when it was not in the resources. Nothing was
    /// compiled; read it and call again.
    pub missing_template_url: Option<String>,

    /// `styleUrls` and template `<link>` hrefs that were not in the
    /// resources. Read the ones that can be read and call again.
    pub missing_style_urls: Vec<String>,

    /// The inline styles that `resolvedResources.processedStyles` does not
    /// have. Process them and call again.
    pub unprocessed_styles: Vec<InlineStyle>,

    /// The HMR fingerprint of the source for `compiledClassNames` (as
    /// `componentHmrFingerprint` computes it), or `null` when it did not
    /// parse.
    pub fingerprint: Option<String>,

    /// The `HmrComponent.fingerprint` of the class in this source.
    pub component_fingerprint: Option<String>,

    /// Parse and compile errors (and other diagnostics).
    pub errors: Vec<OxcError>,
}

/// Async task for `compileComponentHmrUpdate`.
pub struct CompileComponentHmrUpdateTask {
    source: String,
    filename: String,
    class_name: String,
    options: RustTransformOptions,
    resolved_resources: Option<ResolvedResources>,
    hmr_options: Option<ComponentHmrUpdateOptions>,
}

#[napi]
impl Task for CompileComponentHmrUpdateTask {
    type JsValue = ComponentHmrUpdateResult;
    type Output = ComponentHmrUpdateResult;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        use oxc_angular_compiler::{ComponentHmrUpdateInput, compile_component_hmr_update};

        let rust_resources = convert_resources(self.resolved_resources.take(), &mut self.options);
        let hmr_options = self.hmr_options.take().unwrap_or_default();
        let compiled_class_names: Option<Vec<&str>> = hmr_options
            .compiled_class_names
            .as_ref()
            .map(|names| names.iter().map(String::as_str).collect());
        let input = ComponentHmrUpdateInput {
            class_name: &self.class_name,
            source_fingerprint: hmr_options.source_fingerprint.as_deref(),
            compiled_class_names: compiled_class_names.as_deref(),
        };

        let update = compile_guarded(|| {
            compile_component_hmr_update(
                &Allocator::default(),
                &self.filename,
                &self.source,
                &input,
                Some(&self.options),
                rust_resources.as_ref(),
            )
        })
        .unwrap_or_else(|no_thread| {
            // Nothing is sent, as when compiling fails.
            let diagnostic = no_thread.diagnostic();
            let mut update = no_thread.shallow;
            update.module = None;
            update.template_js = String::new();
            update.styles = None;
            update.diagnostics.insert(0, diagnostic);
            update
        });

        Ok(ComponentHmrUpdateResult {
            hmr_module: update.module.unwrap_or_default(),
            component_id: update.component_id,
            template_js: update.template_js,
            styles: update.styles,
            template_url: update.template_url,
            style_urls: update.style_urls,
            template_style_urls: update.template_style_urls,
            missing_template_url: update.missing_template_url,
            missing_style_urls: update.missing_style_urls,
            unprocessed_styles: js_inline_styles(update.unprocessed_styles),
            fingerprint: update.fingerprint,
            component_fingerprint: update.component_fingerprint,
            errors: js_errors(&self.filename, Source::File(&self.source), update.diagnostics),
        })
    }

    fn resolve(&mut self, _: napi::Env, result: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(result)
    }
}

/// Compile the HMR update module of one component, with the options of the
/// full transform (async).
///
/// Takes the `source`, `filename`, `options` and `resolvedResources` that
/// `transformAngularFile` takes, and compiles the update from one parse of
/// the source: the class's metadata is read like the transform reads it
/// (imported values included with `resolveImportedValues`), and the template
/// is compiled with the same options (`preserveWhitespaces`, i18n message
/// ids, `angularVersion`, `filename` for i18n names and error locations,
/// template stylesheet links). The module's `template`, `consts`, `decls`,
/// `vars`, `ngContentSelectors` and `styles` are those of the transform's
/// ɵcmp, except that constants are numbered from `_c0` and a `@defer` block
/// of a class with `deferredImports` gets no dependency function.
///
/// Resources the class needs but `resolvedResources` lacks come back in
/// `missingTemplateUrl` / `missingStyleUrls`: read them and call again.
///
/// With the `moduleCache` of the transform, what that found out about the
/// imports of the file is known already.
#[napi]
pub fn compile_component_hmr_update(
    source: String,
    filename: String,
    class_name: String,
    options: Option<TransformOptions>,
    resolved_resources: Option<ResolvedResources>,
    hmr_options: Option<ComponentHmrUpdateOptions>,
    module_cache: Option<&ModuleCache>,
) -> AsyncTask<CompileComponentHmrUpdateTask> {
    let options = ModuleCache::compiler_options(options, module_cache);
    AsyncTask::new(CompileComponentHmrUpdateTask {
        source,
        filename,
        class_name,
        options,
        resolved_resources,
        hmr_options,
    })
}

/// Sync version of `compileComponentHmrUpdate`.
///
/// # Errors
///
/// Never: compile errors are reported in the result's `errors`.
#[napi]
pub fn compile_component_hmr_update_sync(
    source: String,
    filename: String,
    class_name: String,
    options: Option<TransformOptions>,
    resolved_resources: Option<ResolvedResources>,
    hmr_options: Option<ComponentHmrUpdateOptions>,
    module_cache: Option<&ModuleCache>,
) -> napi::Result<ComponentHmrUpdateResult> {
    let options = ModuleCache::compiler_options(options, module_cache);
    CompileComponentHmrUpdateTask {
        source,
        filename,
        class_name,
        options,
        resolved_resources,
        hmr_options,
    }
    .compute()
}

/// URL-encode a component ID for use in import URLs.
///
/// # Arguments
///
/// * `component_id` - The component ID to encode
///
/// # Returns
///
/// URL-encoded component ID.
#[napi]
pub fn encode_component_id(component_id: String) -> String {
    component_id.replace('/', "%2F").replace('@', "%40").replace(' ', "%20")
}

/// Decode a URL-encoded component ID.
///
/// # Arguments
///
/// * `encoded_id` - The URL-encoded component ID
///
/// # Returns
///
/// Decoded component ID.
#[napi]
pub fn decode_component_id(encoded_id: String) -> String {
    encoded_id.replace("%2F", "/").replace("%40", "@").replace("%20", " ")
}

/// Parse a component ID into its parts.
///
/// # Arguments
///
/// * `component_id` - The component ID (path@ClassName)
///
/// # Returns
///
/// Object with `filePath` and `className` properties.
#[napi]
pub fn parse_component_id(component_id: String) -> ComponentIdParts {
    if let Some(idx) = component_id.rfind('@') {
        ComponentIdParts {
            file_path: component_id[..idx].to_string(),
            class_name: component_id[idx + 1..].to_string(),
        }
    } else {
        ComponentIdParts { file_path: component_id, class_name: String::new() }
    }
}

/// Parts of a component ID.
#[napi(object)]
pub struct ComponentIdParts {
    /// The file path part of the component ID.
    pub file_path: String,

    /// The class name part of the component ID.
    pub class_name: String,
}

/// Encapsulate CSS styles for a component using attribute selectors.
///
/// This implements Angular's ViewEncapsulation.Emulated behavior,
/// scoping CSS styles to a component by adding attribute selectors.
///
/// # Arguments
///
/// * `css` - The CSS source code to encapsulate
/// * `component_id` - The component's unique identifier (typically a hash)
/// * `angular_version` - The Angular version to match. Versions before
///   v22.0.0-rc.0 keep the legacy `polyfill-*` / `::shadow` / `::content`
///   handling. When not set, assumes the latest Angular version.
///
/// # Returns
///
/// The CSS with all selectors scoped to the component.
///
/// # Errors
///
/// Throws when the CSS nests too deep to scope on the calling thread and a
/// thread with a larger stack could not be started.
///
/// # Example
///
/// Input:
/// ```css
/// .button { color: red; }
/// ```
///
/// Output (with component_id "abc123"):
/// ```css
/// .button[ng-cabc123] { color: red; }
/// ```
#[napi]
pub fn encapsulate_style(
    css: String,
    component_id: String,
    angular_version: Option<AngularVersion>,
) -> napi::Result<String> {
    let angular_version = angular_version.map(Into::into);
    // Nested CSS rules are scoped recursively.
    Ok(compile_guarded(|| {
        rust_encapsulate_style_for_version(&css, &component_id, angular_version)
    })?)
}

/// Minify a component's stylesheet that is not compiled into a component definition: in JIT mode,
/// the component imports it and Angular scopes it at run time.
///
/// # Arguments
///
/// * `css` - The CSS to minify
/// * `targets` - The browsers to support, as in `TransformOptions.componentStyleTargets`
/// * `include` - The features to lower always, as in `TransformOptions.componentStyleInclude`
/// * `exclude` - The features to keep, as in `TransformOptions.componentStyleExclude`
///
/// # Returns
///
/// The minified CSS. A rule that cannot be parsed stays as it is.
///
/// # Errors
///
/// Throws when the CSS nests too deep to minify on the calling thread and a
/// thread with a larger stack could not be started.
#[napi]
pub fn minify_component_style(
    css: String,
    targets: Option<StyleTargets>,
    include: Option<u32>,
    exclude: Option<u32>,
) -> napi::Result<String> {
    let targets = Some(style_targets(targets, include, exclude));
    // Nested CSS rules are minified recursively.
    let minified = compile_guarded(|| rust_minify_component_style(&css, targets))?;
    Ok(minified.unwrap_or(css))
}

/// URLs extracted from @Component decorators in a file.
#[napi(object)]
pub struct ComponentUrls {
    /// Template URLs from templateUrl properties.
    pub template_urls: Vec<String>,
    /// Style URLs from styleUrl and styleUrls properties.
    pub style_urls: Vec<String>,
    /// The styles from styles properties, when asked for.
    pub inline_styles: Vec<String>,
}

/// Extract templateUrl and styleUrls from all @Component decorators in a file.
///
/// This parses a TypeScript file and reads the URL references of every
/// @Component decorator in it the way `transformAngularFile` reads them.
///
/// # Arguments
///
/// * `source` - The TypeScript source code
/// * `filename` - The filename (used for source type detection)
/// * `options` - The options the file will be transformed with. Only the
///   decorator-evaluation ones matter (`resolveImportedValues`, `baseDir`,
///   `tsconfigPath`, `resolvedImports`): with them, a URL held in a `const`
///   imported from another file is found as the transform will look it up.
/// * `with_styles` - Whether to read the `styles` of the components too
///
/// # Returns
///
/// A `ComponentUrls` containing all template and style URLs found.
pub fn extract_component_urls_sync(
    source: &str,
    filename: &str,
    options: &RustTransformOptions,
    with_styles: bool,
) -> ComponentUrls {
    let allocator = Allocator::default();
    let urls = oxc_angular_compiler::extract_component_resources(
        &allocator,
        filename,
        source,
        Some(options),
        with_styles,
    );
    ComponentUrls {
        template_urls: urls.template_urls,
        style_urls: urls.style_urls,
        inline_styles: urls.inline_styles,
    }
}

/// Async task for extracting component URLs.
pub struct ExtractComponentUrlsTask {
    source: Utf16String,
    filename: String,
    options: RustTransformOptions,
    with_styles: bool,
}

#[napi]
impl Task for ExtractComponentUrlsTask {
    type JsValue = ComponentUrls;
    type Output = ComponentUrls;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        let source = utf8_text(&self.source);
        Ok(compile_guarded(|| {
            extract_component_urls_sync(&source, &self.filename, &self.options, self.with_styles)
        })?)
    }

    fn resolve(&mut self, _: napi::Env, result: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(result)
    }
}

/// Extract templateUrl and styleUrls from all @Component decorators in a file (async).
///
/// Runs on a worker thread. Pass the `TransformOptions` the file will be
/// transformed with, so the URLs are read the same way, and the `ModuleCache`.
///
/// `withStyles` also gives the `styles` of the components (`inlineStyles`). A
/// build tool that changes them can pass them processed to the first transform,
/// as `ResolvedResources.processedStyles`, instead of transforming the file
/// again for its `unprocessedStyles`.
#[napi]
pub fn extract_component_urls(
    source: Utf16String,
    filename: String,
    options: Option<TransformOptions>,
    module_cache: Option<&ModuleCache>,
    with_styles: Option<bool>,
) -> AsyncTask<ExtractComponentUrlsTask> {
    let options = ModuleCache::compiler_options(options, module_cache);
    let with_styles = with_styles.unwrap_or(false);
    AsyncTask::new(ExtractComponentUrlsTask { source, filename, options, with_styles })
}

/// The HMR fingerprint of a component file.
#[napi(object)]
pub struct ComponentHmrFingerprint {
    /// Hash of the source with the templates and styles of the named components
    /// left out.
    pub fingerprint: String,
    /// The named classes whose `@Component({...})` was read, in source order.
    pub components: Vec<String>,
    /// For each of `components`, the hash of its templates and styles, as
    /// written.
    pub component_fingerprints: Vec<String>,
}

/// What a compiled component has that an HMR update can change.
#[derive(Default)]
#[napi(object)]
pub struct HmrComponent {
    /// The class name.
    pub class_name: String,
    /// The hash of its templates and styles, as written
    /// (`ComponentHmrFingerprint.componentFingerprints`). After an edit, only a
    /// component with another one needs an update.
    pub fingerprint: String,
    /// Its `templateUrl`, as written.
    pub template_url: Option<String>,
    /// Its `styleUrl` / `styleUrls` entries, then the `href` of each stylesheet
    /// `<link>` in its template, as written.
    pub style_urls: Vec<String>,
}

/// Take the HMR fingerprint of a component file, from one parse.
///
/// Only `classNames` (the components `transformAngularFile` compiled) are
/// read, through Angular's `@Component` found by its `@angular/core` import.
/// Their `template`, `templateUrl`, `styles`, `styleUrl` and `styleUrls` are
/// left out, whether they are there or not. A source with syntax errors leaves
/// nothing out.
///
/// The result equals `TransformResult.hmrFingerprint` for the same source
/// and class names, so a build tool can compare the two to decide between an
/// HMR update (equal: only those fields changed) and a full reload.
///
/// # Errors
///
/// Throws when the source nests too deep for the calling thread and a thread with a
/// larger stack could not be started.
#[napi]
pub fn component_hmr_fingerprint(
    source: String,
    filename: String,
    class_names: Vec<String>,
) -> napi::Result<ComponentHmrFingerprint> {
    let class_names: Vec<&str> = class_names.iter().map(String::as_str).collect();
    let result = compile_guarded(|| {
        oxc_angular_compiler::component_hmr_fingerprint(
            &Allocator::default(),
            &filename,
            &source,
            &class_names,
        )
    })?;
    Ok(ComponentHmrFingerprint {
        fingerprint: result.fingerprint,
        components: result.components,
        component_fingerprints: result.component_fingerprints,
    })
}

/// Top-level declarations extracted from a TypeScript file for HMR.
///
/// These are the symbols that can be passed as local dependencies to
/// the HMR update function.
#[napi(object)]
pub struct TopLevelDeclarations {
    /// Names of all top-level declarations in the file.
    ///
    /// Includes: classes, functions, const enums, variables, and imports.
    /// Excludes: type-only imports, interfaces, type aliases.
    pub names: Vec<String>,
}

/// Extract top-level declaration names from a TypeScript file.
///
/// This implements the `getTopLevelDeclarationNames` function from Angular's
/// compiler-cli `extract_dependencies.ts`. It finds all top-level symbols that
/// could be referenced in component code and need to be passed to the HMR
/// update function.
///
/// # Arguments
///
/// * `source` - The TypeScript source code
/// * `filename` - The filename (used for source type detection)
///
/// # Returns
///
/// A `TopLevelDeclarations` containing all top-level declaration names.
///
/// # Example
///
/// For source code:
/// ```typescript
/// import { Component } from '@angular/core';
/// import * as utils from './utils';
/// import type { SomeType } from './types'; // excluded (type-only)
///
/// const config = { ... };
/// function helper() { ... }
///
/// @Component({ ... })
/// export class MyComponent { ... }
/// ```
///
/// Returns names: `["Component", "utils", "config", "helper", "MyComponent"]`
pub fn extract_top_level_declarations_sync(
    source: String,
    filename: String,
) -> TopLevelDeclarations {
    use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind, Statement};
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    let allocator = Allocator::default();
    let source_type = SourceType::from_path(&filename).unwrap_or_default();

    let parser_ret = Parser::new(&allocator, &source, source_type).parse();
    let program = &parser_ret.program;

    let mut names = Vec::new();

    // Process top-level statements
    for stmt in &program.body {
        match stmt {
            // Class declarations: class Foo { ... }
            Statement::ClassDeclaration(class) => {
                if let Some(id) = &class.id {
                    names.push(id.name.to_string());
                }
            }

            // Function declarations: function foo() { ... }
            Statement::FunctionDeclaration(func) => {
                if let Some(id) = &func.id {
                    names.push(id.name.to_string());
                }
            }

            // Enum declarations: enum Foo { ... } or const enum Foo { ... }
            Statement::TSEnumDeclaration(enum_decl) => {
                names.push(enum_decl.id.name.to_string());
            }

            // Variable declarations: const foo = ..., let bar = ...
            Statement::VariableDeclaration(var_decl) => {
                for decl in &var_decl.declarations {
                    track_binding_pattern_names(&decl.id, &mut names);
                }
            }

            // Export default: export default class Foo { ... }
            Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                    if let Some(id) = &class.id {
                        names.push(id.name.to_string());
                    }
                }
                ExportDefaultDeclarationKind::FunctionDeclaration(func) => {
                    if let Some(id) = &func.id {
                        names.push(id.name.to_string());
                    }
                }
                _ => {}
            },

            // Export declaration: export class Foo { ... }, export const foo = ...
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::ClassDeclaration(class) => {
                    if let Some(id) = &class.id {
                        names.push(id.name.to_string());
                    }
                }
                Declaration::FunctionDeclaration(func) => {
                    if let Some(id) = &func.id {
                        names.push(id.name.to_string());
                    }
                }
                Declaration::TSEnumDeclaration(enum_decl) => {
                    names.push(enum_decl.id.name.to_string());
                }
                Declaration::VariableDeclaration(var_decl) => {
                    for d in &var_decl.declarations {
                        track_binding_pattern_names(&d.id, &mut names);
                    }
                }
                _ => {}
            },

            // Module declarations (imports)
            Statement::ImportDeclaration(import) => {
                // Skip type-only imports: import type { ... } from '...'
                if import.import_kind.is_type() {
                    continue;
                }

                if let Some(specifiers) = &import.specifiers {
                    for specifier in specifiers {
                        match specifier {
                            // import foo from 'foo'
                            oxc_ast::ast::ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                                names.push(s.local.name.to_string());
                            }
                            // import * as foo from 'foo'
                            oxc_ast::ast::ImportDeclarationSpecifier::ImportNamespaceSpecifier(
                                s,
                            ) => {
                                names.push(s.local.name.to_string());
                            }
                            // import { foo } from 'foo' or import { foo as bar } from 'foo'
                            oxc_ast::ast::ImportDeclarationSpecifier::ImportSpecifier(s) => {
                                // Skip type-only specifiers
                                if !s.import_kind.is_type() {
                                    names.push(s.local.name.to_string());
                                }
                            }
                        }
                    }
                }
            }

            _ => {}
        }
    }

    TopLevelDeclarations { names }
}

/// Helper to extract names from binding patterns (destructuring).
fn track_binding_pattern_names(pattern: &oxc_ast::ast::BindingPattern, names: &mut Vec<String>) {
    use oxc_ast::ast::BindingPattern;

    match pattern {
        BindingPattern::BindingIdentifier(id) => {
            names.push(id.name.to_string());
        }
        BindingPattern::ObjectPattern(obj) => {
            for prop in &obj.properties {
                track_binding_pattern_names(&prop.value, names);
            }
            if let Some(rest) = &obj.rest {
                track_binding_pattern_names(&rest.argument, names);
            }
        }
        BindingPattern::ArrayPattern(arr) => {
            for elem in arr
                .elements
                .iter()
                .filter_map(oxc_ast::ast::ArrayPatternElement::as_binding_pattern)
            {
                track_binding_pattern_names(elem, names);
            }
            if let Some(rest) = &arr.rest {
                track_binding_pattern_names(&rest.argument, names);
            }
        }
        BindingPattern::AssignmentPattern(assign) => {
            track_binding_pattern_names(&assign.left, names);
        }
    }
}

/// Pre-resolved external resources for file transformation.
///
/// Note: NAPI-RS converts JavaScript plain objects (Record/object) to Rust HashMap,
/// NOT JavaScript Map objects. Pass plain objects, not `new Map()`.
#[derive(Default)]
#[napi(object)]
pub struct ResolvedResources {
    /// Map from templateUrl path to resolved template content.
    /// Pass as a plain object: `{ './template.html': 'content' }`, not `new Map()`.
    #[napi(ts_type = "Record<string, string>")]
    pub templates: HashMap<String, String>,

    /// Map from styleUrl path to resolved (preprocessed) style content.
    /// Pass as a plain object: `{ './styles.scss': ['compiled css'] }`, not `new Map()`.
    #[napi(ts_type = "Record<string, string[]>")]
    pub styles: HashMap<String, Vec<String>>,

    /// The CSS of inline styles, for a build tool that preprocesses those too.
    ///
    /// Only the compiler sees all of them (constants, `<style>` elements in
    /// templates). Pass `[]` to get the ones to process in the result's
    /// `unprocessedStyles`, then call again with their CSS. Without it,
    /// inline styles are plain CSS.
    pub processed_styles: Option<Vec<ProcessedStyle>>,
}

/// A style written in a component: in `styles`, or in a `<style>` element of
/// its template.
#[derive(Default)]
#[napi(object)]
pub struct InlineStyle {
    /// The text, as the compiler reads it.
    pub source: String,

    /// The `templateUrl`, as written, of the template with the `<style>`
    /// element. Not set for a style in the component's file.
    pub template_url: Option<String>,
}

/// An inline style and the CSS to use for it.
#[derive(Default)]
#[napi(object)]
pub struct ProcessedStyle {
    /// `InlineStyle.source`.
    pub source: String,

    /// `InlineStyle.templateUrl`.
    pub template_url: Option<String>,

    /// The CSS.
    pub css: String,
}

/// Converts resolved resources to Rust types. The inline styles are an option there.
fn convert_resources(
    resources: Option<ResolvedResources>,
    options: &mut RustTransformOptions,
) -> Option<oxc_angular_compiler::ResolvedResources> {
    let ResolvedResources { templates, styles, processed_styles } = resources?;
    options.processed_styles = processed_styles.map(|styles| {
        styles
            .into_iter()
            .map(|style| oxc_angular_compiler::ProcessedStyle {
                style: oxc_angular_compiler::InlineStyle {
                    source: style.source,
                    template_url: style.template_url,
                },
                css: style.css,
            })
            .collect()
    });
    Some(oxc_angular_compiler::ResolvedResources { templates, styles })
}

fn js_inline_styles(styles: Vec<oxc_angular_compiler::InlineStyle>) -> Vec<InlineStyle> {
    styles
        .into_iter()
        .map(|style| InlineStyle { source: style.source, template_url: style.template_url })
        .collect()
}

/// The files imports lead to and what they hold, kept for the next files.
///
/// With `resolveImportedValues`, the compiler looks up and reads the files the
/// compiled file imports, directly or not. Files compiled with the same
/// `ModuleCache` share that work; without one, each does it again.
///
/// It is believed as it is: call `evict` when the content of a file changes,
/// and `clear` when one appears or goes away.
#[napi]
#[derive(Default)]
pub struct ModuleCache {
    #[cfg(feature = "cross_file_elision")]
    modules: oxc_angular_compiler::ModuleCache,
}

#[napi]
impl ModuleCache {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget everything. A file being compiled meanwhile may still use what
    /// was known before.
    #[napi]
    pub fn clear(&self) {
        #[cfg(feature = "cross_file_elision")]
        self.modules.clear();
    }

    /// Forget what the script at the absolute `path` held, whose content
    /// changed, and what was found out with it. Where imports lead stays
    /// known: for a `package.json`, as for a file that appeared or went away,
    /// call `clear`.
    #[napi]
    #[cfg_attr(not(feature = "cross_file_elision"), expect(unused_variables))]
    pub fn evict(&self, path: String) {
        #[cfg(feature = "cross_file_elision")]
        self.modules.evict(std::path::Path::new(&path));
    }

    /// `options` for the compiler, with `cache` when there is one.
    fn compiler_options(
        options: Option<TransformOptions>,
        cache: Option<&Self>,
    ) -> RustTransformOptions {
        #[cfg_attr(not(feature = "cross_file_elision"), expect(unused_mut))]
        let mut options: RustTransformOptions = options.unwrap_or_default().into();
        #[cfg(feature = "cross_file_elision")]
        {
            options.module_cache = cache.map(|cache| cache.modules.clone());
        }
        #[cfg(not(feature = "cross_file_elision"))]
        let _ = cache;
        options
    }
}

/// Async task for full Angular file transformation.
pub struct TransformAngularFileTask {
    source: Utf16String,
    filename: String,
    options: RustTransformOptions,
    resolved_resources: Option<ResolvedResources>,
}

#[napi]
impl Task for TransformAngularFileTask {
    type JsValue = TransformResult;
    type Output = TransformResult;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        use oxc_angular_compiler::transform_angular_file;

        let source = utf8_text(&self.source);
        let rust_resources = convert_resources(self.resolved_resources.take(), &mut self.options);

        let result = compile_guarded(|| {
            transform_angular_file(
                &Allocator::default(),
                &self.filename,
                &source,
                Some(&self.options),
                rust_resources.as_ref(),
            )
        })
        .unwrap_or_else(|no_thread| {
            // The shallow code may hold partly scoped CSS: give none, so a
            // caller that only reads `code` cannot publish it.
            let diagnostic = no_thread.diagnostic();
            let mut result = no_thread.shallow;
            result.diagnostics.insert(0, diagnostic);
            result.code = String::new();
            result.map = None;
            result.template_updates.clear();
            result.style_updates.clear();
            result
        });

        // A warning does not fail a build, as with ngtsc.
        let (errors, warnings) =
            js_errors(&self.filename, Source::File(&source), result.diagnostics)
                .into_iter()
                .partition(|error| matches!(error.severity, Severity::Error));

        Ok(TransformResult {
            code: result.code,
            map: result.map,
            dependencies: result.dependencies,
            template_updates: result.template_updates,
            style_updates: result.style_updates,
            component_decorators: result.component_decorators,
            hmr_fingerprint: result.hmr_fingerprint,
            has_component_without_hmr: result.has_component_without_hmr,
            hmr_components: result
                .hmr_components
                .into_iter()
                .map(|component| HmrComponent {
                    class_name: component.class_name,
                    fingerprint: component.fingerprint,
                    template_url: component.template_url,
                    style_urls: component.style_urls,
                })
                .collect(),
            errors,
            warnings,
            missing_link_urls: result.missing_link_urls,
            unprocessed_styles: js_inline_styles(result.unprocessed_styles),
            dts_declarations: result
                .dts_declarations
                .into_iter()
                .map(|d| DtsDeclaration {
                    class_name: d.class_name,
                    members: d.members,
                    namespace_imports: d.namespace_imports,
                })
                .collect(),
        })
    }

    fn resolve(&mut self, _: napi::Env, result: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(result)
    }
}

/// Transform an Angular TypeScript file to JavaScript (async).
///
/// This performs the complete transformation pipeline:
/// 1. Parse the TypeScript file using oxc_parser
/// 2. Find @Component decorated classes
/// 3. Inline resolved templates and styles
/// 4. Compile templates to Angular IR code
/// 5. Generate JavaScript output using oxc_codegen
///
/// # Arguments
///
/// * `source` - The TypeScript source code
/// * `filename` - The file path (for source maps and error messages)
/// * `options` - Transformation options
/// * `resolved_resources` - Optional pre-resolved external resources
/// * `module_cache` - Shares what is read of imported files with the other
///   files compiled with it
///
/// # Returns
///
/// A `TransformResult` containing the transformed code, dependencies, and any errors.
#[napi]
pub fn transform_angular_file(
    source: Utf16String,
    filename: String,
    options: Option<TransformOptions>,
    resolved_resources: Option<ResolvedResources>,
    module_cache: Option<&ModuleCache>,
) -> AsyncTask<TransformAngularFileTask> {
    let options = ModuleCache::compiler_options(options, module_cache);
    AsyncTask::new(TransformAngularFileTask { source, filename, options, resolved_resources })
}

#[napi]
pub fn transform_angular_file_sync(
    source: Utf16String,
    filename: String,
    options: Option<TransformOptions>,
    resolved_resources: Option<ResolvedResources>,
    module_cache: Option<&ModuleCache>,
) -> napi::Result<TransformResult> {
    let options = ModuleCache::compiler_options(options, module_cache);
    let mut result = TransformAngularFileTask { source, filename, options, resolved_resources };
    result.compute()
}

// =============================================================================
// Pipe Compilation
// =============================================================================

/// Extracted pipe metadata from a `@Pipe` decorator.
#[napi(object)]
pub struct ExtractedPipeMetadata {
    /// The name of the pipe class.
    pub class_name: String,
    /// Span start of the class declaration.
    pub span_start: u32,
    /// Span end of the class declaration.
    pub span_end: u32,
    /// The pipe name used in templates (from `@Pipe({name: '...'})`)
    pub pipe_name: Option<String>,
    /// Whether the pipe is pure (default: true).
    pub pure: bool,
    /// Whether this is a standalone pipe.
    pub standalone: bool,
}

/// Result of pipe compilation.
#[napi(object)]
pub struct PipeCompileResult {
    /// The compiled pipe definition as JavaScript code.
    pub code: String,
    /// Any errors that occurred during compilation.
    pub errors: Vec<OxcError>,
}

/// Extract pipe metadata from a TypeScript file.
///
/// This parses the file and extracts metadata from `@Pipe` decorators
/// on class declarations.
///
/// # Arguments
///
/// * `source` - The TypeScript source code
/// * `file_path` - The file path (for error messages)
/// * `pipe_name` - The name of the pipe class to extract
/// * `implicit_standalone` - Default value for standalone when not specified (true for Angular v19+)
///
/// # Returns
///
/// The extracted pipe metadata, or None if not found.
pub fn extract_pipe_metadata_sync(
    source: String,
    file_path: String,
    pipe_name: String,
    implicit_standalone: Option<bool>,
) -> Option<ExtractedPipeMetadata> {
    use oxc_angular_compiler::{collect_string_consts, extract_pipe_metadata_in};
    use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind, Statement};
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    let allocator = Allocator::default();
    let source_type = SourceType::from_path(&file_path).unwrap_or_default();
    let implicit_standalone = implicit_standalone.unwrap_or(true);

    let parser_ret = Parser::new(&allocator, &source, source_type).parse();
    let program = &parser_ret.program;
    // Only Angular's `@Pipe` (imported from `@angular/core`) counts, as when compiling.
    let string_consts = collect_string_consts(&allocator, program);

    // Find the pipe class by name
    for stmt in &program.body {
        let class = match stmt {
            Statement::ClassDeclaration(class) => Some(class.as_ref()),
            Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(class) => Some(class.as_ref()),
                _ => None,
            },
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::ClassDeclaration(class) => Some(class.as_ref()),
                _ => None,
            },
            _ => None,
        };

        if let Some(class) = class {
            // Check if this is the pipe we're looking for
            let Some(id) = &class.id else {
                continue;
            };
            if id.name.as_str() != pipe_name {
                continue;
            }

            // Extract metadata from @Pipe decorator
            if let Some(metadata) = extract_pipe_metadata_in(
                &allocator,
                class,
                implicit_standalone,
                Some(&source),
                Some(&string_consts),
            ) {
                return Some(ExtractedPipeMetadata {
                    class_name: metadata.class_name.to_string(),
                    span_start: metadata.class_span.start,
                    span_end: metadata.class_span.end,
                    pipe_name: metadata.pipe_name.map(|n| n.to_string()),
                    pure: metadata.pure,
                    standalone: metadata.standalone,
                });
            }
        }
    }

    None
}

/// Compile a pipe from a TypeScript file.
///
/// This parses the file, extracts metadata from the `@Pipe` decorator,
/// and compiles it to JavaScript.
///
/// # Arguments
///
/// * `source` - The TypeScript source code
/// * `file_path` - The file path (for error messages)
/// * `pipe_name` - The name of the pipe class to compile
/// * `implicit_standalone` - Default value for standalone when not specified (true for Angular v19+)
///
/// # Returns
///
/// The compiled pipe definition code, or errors if compilation failed.
pub fn compile_pipe_sync(
    source: String,
    file_path: String,
    pipe_name: String,
    implicit_standalone: Option<bool>,
) -> PipeCompileResult {
    use oxc_angular_compiler::output::emitter::JsEmitter;
    use oxc_angular_compiler::{
        R3PipeMetadataBuilder, collect_string_consts, compile_pipe, extract_pipe_metadata_in,
    };
    use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind, Statement};
    use oxc_parser::Parser;
    use oxc_span::SourceType;
    use oxc_str::Ident;

    let allocator = Allocator::default();
    let source_type = SourceType::from_path(&file_path).unwrap_or_default();
    let implicit_standalone = implicit_standalone.unwrap_or(true);

    let parser_ret = Parser::new(&allocator, &source, source_type).parse();
    let program = &parser_ret.program;
    // Only Angular's `@Pipe` (imported from `@angular/core`) counts, as when compiling.
    let string_consts = collect_string_consts(&allocator, program);

    // Find the pipe class by name
    for stmt in &program.body {
        let class = match stmt {
            Statement::ClassDeclaration(class) => Some(class.as_ref()),
            Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(class) => Some(class.as_ref()),
                _ => None,
            },
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::ClassDeclaration(class) => Some(class.as_ref()),
                _ => None,
            },
            _ => None,
        };

        if let Some(class) = class {
            // Check if this is the pipe we're looking for
            let Some(id) = &class.id else {
                continue;
            };
            if id.name.as_str() != pipe_name {
                continue;
            }

            // Extract metadata from @Pipe decorator
            if let Some(metadata) = extract_pipe_metadata_in(
                &allocator,
                class,
                implicit_standalone,
                Some(&source),
                Some(&string_consts),
            ) {
                // Create type expression for the pipe class
                use oxc_allocator::Box;
                use oxc_angular_compiler::output::ast::{OutputExpression, ReadVarExpr};

                let type_expr = OutputExpression::ReadVar(Box::new_in(
                    ReadVarExpr { name: metadata.class_name, source_span: None },
                    &&allocator,
                ));

                // Build R3PipeMetadata
                let mut builder = R3PipeMetadataBuilder::new(metadata.class_name, type_expr)
                    .pure(metadata.pure)
                    .is_standalone(metadata.standalone);

                if let Some(name) = &metadata.pipe_name {
                    builder = builder.pipe_name(Ident::from(name.as_str()));
                }

                let r3_metadata = builder.build();
                let result = compile_pipe(&allocator, "i0", &r3_metadata, implicit_standalone);
                let emitter = JsEmitter::new();
                let code = emitter.emit_expression(&result.expression);

                return PipeCompileResult { code, errors: vec![] };
            }
        }
    }

    // Pipe not found
    PipeCompileResult {
        code: String::new(),
        errors: vec![OxcError::new(format!("Pipe '{pipe_name}' not found in file"))],
    }
}

// =============================================================================
// Component Metadata Extraction
// =============================================================================

/// Host metadata extracted from a `@Component` decorator.
#[napi(object)]
pub struct ComponentHostMetadata {
    /// Host property bindings: [[key, value], ...].
    pub properties: Vec<Vec<String>>,
    /// Host attribute bindings: [[key, value], ...].
    pub attributes: Vec<Vec<String>>,
    /// Host event listeners: [[key, value], ...].
    pub listeners: Vec<Vec<String>>,
    /// Static class attribute binding.
    pub class_attr: Option<String>,
    /// Static style attribute binding.
    pub style_attr: Option<String>,
}

/// Host directive metadata extracted from a `@Component` decorator.
#[napi(object)]
pub struct ExtractedHostDirective {
    /// The directive class name.
    pub directive: String,
    /// Input mappings: [[publicName, internalName], ...].
    pub inputs: Vec<Vec<String>>,
    /// Output mappings: [[publicName, internalName], ...].
    pub outputs: Vec<Vec<String>>,
    /// Whether this is a forward reference.
    pub is_forward_reference: bool,
}

/// Extracted input metadata from an `@Input` decorator.
#[napi(object)]
pub struct ExtractedInputMetadata {
    /// The property name on the class.
    pub class_property_name: String,
    /// The binding property name (can differ from class property name).
    pub binding_property_name: String,
    /// Whether this input is required.
    pub required: bool,
    /// Whether this is a signal-based input.
    pub is_signal: bool,
    /// Transform function expression as emitted JavaScript (if present).
    pub transform: Option<String>,
}

/// Extracted output metadata from an `@Output` decorator.
#[napi(object)]
pub struct ExtractedOutputMetadata {
    /// The property name on the class.
    pub class_property_name: String,
    /// The binding property name (can differ from class property name).
    pub binding_property_name: String,
}

/// Extracted query metadata from `@ViewChild`, `@ViewChildren`, `@ContentChild`, or `@ContentChildren` decorators.
#[napi(object)]
pub struct ExtractedQueryMetadata {
    /// The property name on the class.
    pub property_name: String,
    /// The query predicate (serialized as a string).
    pub predicate: String,
    /// Whether to include only direct children or all descendants.
    pub descendants: Option<bool>,
    /// Whether this query should collect only static results.
    #[napi(js_name = "static")]
    pub is_static: Option<bool>,
    /// An expression representing a type to read from each matched node.
    pub read: Option<String>,
    /// Whether this query returns only the first matching result (ViewChild/ContentChild vs ViewChildren/ContentChildren).
    pub first: bool,
}

/// Extracted component metadata from a `@Component` decorator.
#[napi(object)]
pub struct ExtractedComponentMetadata {
    /// The name of the component class.
    pub class_name: String,
    /// Span start of the class declaration.
    pub span_start: u32,
    /// Span end of the class declaration.
    pub span_end: u32,
    /// The CSS selector.
    pub selector: Option<String>,
    /// Inline template string: the text Angular compiles, which for a literal
    /// written with escapes is what Angular's `EscapedCharacterCursor` reads
    /// from its raw text (`'\400'` is `"Ā"`, `\` CR LF keeps the LF). A lone
    /// surrogate (`'\uD83D'`) is kept as that one code unit.
    pub template: Option<napi::bindgen_prelude::Utf16String>,
    /// URL to an external template file.
    pub template_url: Option<String>,
    /// Inline styles array.
    pub styles: Vec<String>,
    /// `false` when `styles` could not be statically evaluated (e.g. it
    /// references an imported value): `styles` is then empty and must be
    /// treated as "unknown", not as "the component has no styles".
    pub styles_resolved: bool,
    /// URLs to external stylesheet files.
    pub style_urls: Vec<String>,
    /// Whether this is a standalone component.
    pub standalone: bool,
    /// View encapsulation mode: "Emulated" | "None" | "ShadowDom" |
    /// "ExperimentalIsolatedShadowDom".
    #[napi(ts_type = "'Emulated' | 'None' | 'ShadowDom' | 'ExperimentalIsolatedShadowDom'")]
    pub encapsulation: String,
    /// Change detection strategy the decorator sets: "OnPush" | "Eager" |
    /// "Default" (the name of "Eager" before v22). Without one Angular uses
    /// "OnPush" since v22, and "Default" before.
    #[napi(ts_type = "'OnPush' | 'Eager' | 'Default'")]
    pub change_detection: Option<String>,
    /// Host bindings and listeners.
    pub host: Option<ComponentHostMetadata>,
    /// Component imports (for standalone components).
    pub imports: Vec<String>,
    /// Exported names for template references.
    pub export_as: Option<String>,
    /// Whether to preserve whitespace in templates.
    pub preserve_whitespaces: bool,
    /// Providers expression as emitted JavaScript (if present).
    pub providers: Option<String>,
    /// View providers expression as emitted JavaScript (if present).
    pub view_providers: Option<String>,
    /// Animations expression as emitted JavaScript (if present).
    pub animations: Option<String>,
    /// Schema identifiers.
    pub schemas: Vec<String>,
    /// Host directives configuration.
    pub host_directives: Vec<ExtractedHostDirective>,
    /// Inputs extracted from @Input decorators on class members.
    pub inputs: Option<Vec<ExtractedInputMetadata>>,
    /// Outputs extracted from @Output decorators on class members.
    pub outputs: Option<Vec<ExtractedOutputMetadata>>,
    /// Content queries extracted from @ContentChild/@ContentChildren decorators.
    pub queries: Option<Vec<ExtractedQueryMetadata>>,
    /// View queries extracted from @ViewChild/@ViewChildren decorators.
    pub view_queries: Option<Vec<ExtractedQueryMetadata>>,
}

/// Extract component metadata from all `@Component` decorated classes in a TypeScript file.
///
/// This parses the file and extracts metadata from `@Component` decorators
/// on class declarations.
///
/// # Arguments
///
/// * `source` - The TypeScript source code
/// * `file_path` - The file path (for error messages and source type detection)
///
/// # Returns
///
/// A vector of `ExtractedComponentMetadata` for each component found.
///
/// # Errors
///
/// Throws when the source nests deeper than 5000 levels, or too deep for the calling
/// thread when a thread with a larger stack could not be started.
#[napi]
pub fn extract_component_metadata_sync(
    source: String,
    file_path: String,
) -> napi::Result<Vec<ExtractedComponentMetadata>> {
    read_guarded(&source, || read_component_metadata(&source, &file_path))
}

fn read_component_metadata(source: &str, file_path: &str) -> Vec<ExtractedComponentMetadata> {
    use oxc_angular_compiler::output::ast::{LiteralValue, OutputExpression};
    use oxc_angular_compiler::output::emitter::JsEmitter;
    use oxc_angular_compiler::{
        ChangeDetectionStrategy as RustChangeDetection, QueryPredicate,
        ViewEncapsulation as RustViewEncapsulation, build_import_map, collect_string_consts,
        extract_class_queries, extract_component_metadata, extract_input_metadata_in,
        extract_output_metadata_in,
    };
    use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind, Statement};
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    let allocator = Allocator::default();
    let source_type = SourceType::from_path(file_path).unwrap_or_default();
    // Use implicit_standalone=true (v19+ default)
    let implicit_standalone = true;

    let parser_ret = Parser::new(&allocator, source, source_type).parse();
    let program = &parser_ret.program;

    // Build import map for component metadata extraction
    let import_map = build_import_map(&allocator, &program.body, None);
    let string_consts = collect_string_consts(&allocator, program);

    let mut results = Vec::new();
    let emitter = JsEmitter::new();

    // Walk statements looking for class declarations
    for stmt in &program.body {
        let class = match stmt {
            Statement::ClassDeclaration(class) => Some(class.as_ref()),
            Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(class) => Some(class.as_ref()),
                _ => None,
            },
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::ClassDeclaration(class) => Some(class.as_ref()),
                _ => None,
            },
            _ => None,
        };

        if let Some(class) = class {
            // Extract metadata from @Component decorator
            if let Some(metadata) = extract_component_metadata(
                &allocator,
                class,
                implicit_standalone,
                &import_map,
                Some(source),
                &string_consts,
            ) {
                // Convert encapsulation to string
                let encapsulation = match metadata.encapsulation {
                    RustViewEncapsulation::Emulated => "Emulated",
                    RustViewEncapsulation::None => "None",
                    RustViewEncapsulation::ShadowDom => "ShadowDom",
                    RustViewEncapsulation::ExperimentalIsolatedShadowDom => {
                        "ExperimentalIsolatedShadowDom"
                    }
                }
                .to_string();

                let change_detection = metadata.change_detection.map(|strategy| {
                    match strategy {
                        RustChangeDetection::OnPush => "OnPush",
                        RustChangeDetection::Eager => "Eager",
                        RustChangeDetection::Default => "Default",
                    }
                    .to_string()
                });

                // Convert host metadata
                let host = metadata.host.as_ref().map(|h| ComponentHostMetadata {
                    properties: h
                        .properties
                        .iter()
                        .map(|(k, v)| vec![k.to_string(), v.to_string()])
                        .collect(),
                    // A static attribute is its string; a dynamic one
                    // (`role: make()`) is the expression `hostAttrs` emits.
                    attributes: h
                        .attributes
                        .iter()
                        .map(|(k, v)| {
                            let value = match v {
                                OutputExpression::Literal(lit) => match &lit.value {
                                    LiteralValue::String(s) => s.to_string(),
                                    _ => emitter.emit_expression(v),
                                },
                                _ => emitter.emit_expression(v),
                            };
                            vec![k.to_string(), value]
                        })
                        .collect(),
                    listeners: h
                        .listeners
                        .iter()
                        .map(|(k, v)| vec![k.to_string(), v.to_string()])
                        .collect(),
                    class_attr: h.class_attr.as_ref().map(std::string::ToString::to_string),
                    style_attr: h.style_attr.as_ref().map(std::string::ToString::to_string),
                });

                // Convert host directives
                let host_directives: Vec<ExtractedHostDirective> = metadata
                    .host_directives
                    .iter()
                    .map(|hd| ExtractedHostDirective {
                        directive: hd.directive.to_string(),
                        inputs: hd
                            .inputs
                            .iter()
                            .map(|(k, v)| vec![k.to_string(), v.to_string()])
                            .collect(),
                        outputs: hd
                            .outputs
                            .iter()
                            .map(|(k, v)| vec![k.to_string(), v.to_string()])
                            .collect(),
                        is_forward_reference: hd.is_forward_reference,
                    })
                    .collect();

                // Convert providers/viewProviders/animations to JS strings
                let providers = metadata.providers.as_ref().map(|e| emitter.emit_expression(e));
                let view_providers =
                    metadata.view_providers.as_ref().map(|e| emitter.emit_expression(e));
                let animations = metadata.animations.as_ref().map(|e| emitter.emit_expression(e));

                // Extract inputs from @Input decorators (also `@core.Input()`
                // through a namespace import of @angular/core).
                let rust_inputs = extract_input_metadata_in(
                    &allocator,
                    class,
                    Some(source),
                    Some(&string_consts),
                );
                let inputs: Option<Vec<ExtractedInputMetadata>> = if rust_inputs.is_empty() {
                    None
                } else {
                    Some(
                        rust_inputs
                            .iter()
                            .map(|input| ExtractedInputMetadata {
                                class_property_name: input.class_property_name.to_string(),
                                binding_property_name: input.binding_property_name.to_string(),
                                required: input.required,
                                is_signal: input.is_signal,
                                transform: input
                                    .transform_function
                                    .as_ref()
                                    .map(|e| emitter.emit_expression(e)),
                            })
                            .collect(),
                    )
                };

                // Extract outputs from @Output decorators (also `@core.Output()`).
                let rust_outputs =
                    extract_output_metadata_in(&allocator, class, Some(&string_consts));
                let outputs: Option<Vec<ExtractedOutputMetadata>> = if rust_outputs.is_empty() {
                    None
                } else {
                    Some(
                        rust_outputs
                            .iter()
                            .map(|(class_name, binding_name)| ExtractedOutputMetadata {
                                class_property_name: class_name.to_string(),
                                binding_property_name: binding_name.to_string(),
                            })
                            .collect(),
                    )
                };

                // Helper function to serialize query predicate
                fn serialize_predicate(
                    predicate: &QueryPredicate<'_>,
                    emitter: &JsEmitter,
                ) -> String {
                    match predicate {
                        QueryPredicate::Type(expr) => emitter.emit_expression(expr),
                        QueryPredicate::Selectors(selectors) => {
                            // Serialize as JSON array of strings
                            let strings: Vec<String> =
                                selectors.iter().map(|s| format!("\"{s}\"")).collect();
                            format!("[{}]", strings.join(", "))
                        }
                    }
                }

                // View and content queries exactly as the component is compiled
                // (member queries, then `queries:` metadata).
                let (rust_view_queries, rust_content_queries) =
                    extract_class_queries(&allocator, class, Some(source), &string_consts);
                let view_queries: Option<Vec<ExtractedQueryMetadata>> =
                    if rust_view_queries.is_empty() {
                        None
                    } else {
                        Some(
                            rust_view_queries
                                .iter()
                                .map(|q| ExtractedQueryMetadata {
                                    property_name: q.property_name.to_string(),
                                    predicate: serialize_predicate(&q.predicate, &emitter),
                                    descendants: Some(q.descendants),
                                    is_static: Some(q.is_static),
                                    read: q.read.as_ref().map(|e| emitter.emit_expression(e)),
                                    first: q.first,
                                })
                                .collect(),
                        )
                    };

                let queries: Option<Vec<ExtractedQueryMetadata>> =
                    if rust_content_queries.is_empty() {
                        None
                    } else {
                        Some(
                            rust_content_queries
                                .iter()
                                .map(|q| ExtractedQueryMetadata {
                                    property_name: q.property_name.to_string(),
                                    predicate: serialize_predicate(&q.predicate, &emitter),
                                    descendants: Some(q.descendants),
                                    is_static: Some(q.is_static),
                                    read: q.read.as_ref().map(|e| emitter.emit_expression(e)),
                                    first: q.first,
                                })
                                .collect(),
                        )
                    };

                results.push(ExtractedComponentMetadata {
                    class_name: metadata.class_name.to_string(),
                    span_start: metadata.class_span.start,
                    span_end: metadata.class_span.end,
                    selector: metadata.selector.as_ref().map(std::string::ToString::to_string),
                    template: metadata.template.as_ref().map(|template| {
                        napi::bindgen_prelude::Utf16String::from(
                            oxc_angular_compiler::encode_utf16(template).collect::<Vec<u16>>(),
                        )
                    }),
                    template_url: metadata
                        .template_url
                        .as_ref()
                        .map(std::string::ToString::to_string),
                    styles: metadata.styles.iter().map(std::string::ToString::to_string).collect(),
                    styles_resolved: metadata.styles_resolved,
                    style_urls: metadata
                        .style_urls
                        .iter()
                        .map(std::string::ToString::to_string)
                        .collect(),
                    standalone: metadata.standalone,
                    encapsulation,
                    change_detection,
                    host,
                    imports: metadata
                        .imports
                        .iter()
                        .map(std::string::ToString::to_string)
                        .collect(),
                    export_as: if metadata.export_as.is_empty() {
                        None
                    } else {
                        Some(
                            metadata
                                .export_as
                                .iter()
                                .map(oxc_str::Ident::as_str)
                                .collect::<Vec<_>>()
                                .join(","),
                        )
                    },
                    preserve_whitespaces: metadata.preserve_whitespaces.unwrap_or(false),
                    providers,
                    view_providers,
                    animations,
                    schemas: metadata
                        .schemas
                        .iter()
                        .map(std::string::ToString::to_string)
                        .collect(),
                    host_directives,
                    inputs,
                    outputs,
                    queries,
                    view_queries,
                });
            }
        }
    }

    results
}

// =============================================================================
// Injector Compilation
// =============================================================================

/// Input for compiling an injector.
///
/// Injectors are generated from `@NgModule` metadata, not from a decorator.
/// This struct captures the metadata needed to compile an injector definition.
#[derive(Default)]
#[napi(object)]
pub struct InjectorCompileInput {
    /// The name of the injector (typically the NgModule class name).
    pub name: String,

    /// Optional serialized JavaScript expression for providers.
    /// Example: `"[MyService, { provide: TOKEN, useClass: MyImpl }]"`
    pub providers: Option<String>,

    /// Optional array of import class names.
    /// Example: `["CommonModule", "FormsModule"]`
    pub imports: Option<Vec<String>>,
}

/// Result of compiling an injector.
#[napi(object)]
pub struct InjectorNapiCompileResult {
    /// The compiled injector definition as JavaScript code.
    /// Example: `i0.ɵɵdefineInjector({ providers: [...], imports: [...] })`
    pub code: String,

    /// Compilation errors.
    pub errors: Vec<OxcError>,
}

/// Compile an injector from the provided metadata.
///
/// This generates an injector definition like:
/// ```javascript
/// i0.ɵɵdefineInjector({
///   providers: [...],
///   imports: [Module1, Module2]
/// })
/// ```
///
/// # Arguments
///
/// * `input` - The injector metadata (name, providers, imports)
///
/// # Returns
///
/// An `InjectorNapiCompileResult` containing the compiled code or errors.
///
/// # Note
///
/// The `providers` field should be a simple variable name that references
/// a providers array. For complex expressions, the caller should define
/// the expression as a variable first.
pub fn compile_injector_sync(input: InjectorCompileInput) -> InjectorNapiCompileResult {
    use oxc_allocator::Box;
    use oxc_angular_compiler::output::ast::{OutputExpression, ReadVarExpr};
    use oxc_angular_compiler::output::emitter::JsEmitter;
    use oxc_angular_compiler::{R3InjectorMetadataBuilder, compile_injector};
    use oxc_str::Ident;

    let allocator = Allocator::default();

    // Create type expression for the injector class
    let type_expr = OutputExpression::ReadVar(Box::new_in(
        ReadVarExpr { name: Ident::from(input.name.as_str()), source_span: None },
        &&allocator,
    ));

    // Build the metadata
    let mut builder = R3InjectorMetadataBuilder::new(&allocator)
        .name(Ident::from(input.name.as_str()))
        .r#type(type_expr);

    // Add providers if present (as a variable reference)
    if let Some(providers_str) = &input.providers {
        let providers_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from(providers_str.as_str()), source_span: None },
            &&allocator,
        ));
        builder = builder.providers(providers_expr);
    }

    // Add imports if present
    if let Some(imports) = &input.imports {
        for import_name in imports {
            let import_expr = OutputExpression::ReadVar(Box::new_in(
                ReadVarExpr { name: Ident::from(import_name.as_str()), source_span: None },
                &&allocator,
            ));
            builder = builder.add_import(import_expr);
        }
    }

    // Build and compile
    let Some(metadata) = builder.build() else {
        return InjectorNapiCompileResult {
            code: String::new(),
            errors: vec![OxcError::new(
                "Failed to build injector metadata: missing required fields".to_string(),
            )],
        };
    };

    let result = compile_injector(&allocator, "i0", &metadata);
    let emitter = JsEmitter::new();
    let code = emitter.emit_expression(&result.expression);

    InjectorNapiCompileResult { code, errors: vec![] }
}

// =============================================================================
// Class Metadata Compilation
// =============================================================================

/// Result of class metadata compilation.
#[napi(object)]
pub struct ClassMetadataNapiCompileResult {
    /// The compiled setClassMetadata call as JavaScript code.
    /// Example: `(() => { (typeof ngDevMode === "undefined" || ngDevMode) && i0.ɵɵsetClassMetadata(...); })()`
    pub code: String,

    /// Compilation errors.
    pub errors: Vec<OxcError>,
}

/// Compile class metadata for an Angular decorated class.
///
/// This generates a `setClassMetadata` call wrapped in an IIFE with ngDevMode guard:
/// ```javascript
/// (() => {
///   (typeof ngDevMode === "undefined" || ngDevMode) &&
///     i0.ɵɵsetClassMetadata(MyComponent, [...decorators], [...ctorParams], {...propDecorators});
/// })();
/// ```
///
/// The class metadata is used by Angular's TestBed to recompile components with overrides.
///
/// # Arguments
///
/// * `source` - The TypeScript source code
/// * `file_path` - The file path (for error messages)
/// * `class_name` - The name of the class to compile metadata for
/// * `decorator_type` - The decorator type: "Component", "Directive", "Pipe", "Injectable", "NgModule"
///
/// # Returns
///
/// A `ClassMetadataNapiCompileResult` containing the compiled code or errors.
pub fn compile_class_metadata_sync(
    source: String,
    file_path: String,
    class_name: String,
    decorator_type: String,
) -> ClassMetadataNapiCompileResult {
    use oxc_allocator::Box;
    use oxc_angular_compiler::class_metadata::{R3ClassMetadata, compile_class_metadata};
    use oxc_angular_compiler::output::ast::{OutputExpression, ReadVarExpr};
    use oxc_angular_compiler::output::emitter::JsEmitter;
    use oxc_ast::ast::{Class, Declaration, ExportDefaultDeclarationKind, Statement};
    use oxc_parser::Parser;
    use oxc_span::SourceType;
    use oxc_str::Ident;

    let allocator = Allocator::default();
    let source_type = SourceType::from_path(&file_path).unwrap_or_default();

    let parser_ret = Parser::new(&allocator, &source, source_type).parse();
    let program = &parser_ret.program;

    // Find the class by name
    let mut found_class: Option<&Class<'_>> = None;
    for stmt in &program.body {
        let class = match stmt {
            Statement::ClassDeclaration(class) => Some(class.as_ref()),
            Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(class) => Some(class.as_ref()),
                _ => None,
            },
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::ClassDeclaration(class) => Some(class.as_ref()),
                _ => None,
            },
            _ => None,
        };

        if let Some(class) = class
            && let Some(id) = &class.id
            && id.name.as_str() == class_name
        {
            found_class = Some(class);
            break;
        }
    }

    let Some(class) = found_class else {
        return ClassMetadataNapiCompileResult {
            code: String::new(),
            errors: vec![OxcError::new(format!("Class '{class_name}' not found in file"))],
        };
    };

    // Find the target decorator on the class. Like the compiler, only Angular's
    // counts (imported from `@angular/core`), and signal members get a synthetic
    // decorator only when they call Angular's `input()`, `viewChild()`, ...
    let string_consts = oxc_angular_compiler::collect_string_consts(&allocator, program);
    let target_decorator =
        find_angular_decorator(&class.decorators, &decorator_type, &string_consts);

    let Some(decorator) = target_decorator else {
        return ClassMetadataNapiCompileResult {
            code: String::new(),
            errors: vec![OxcError::new(format!(
                "@{decorator_type} decorator not found on class '{class_name}'"
            ))],
        };
    };

    // Build the class type expression
    let type_expr = OutputExpression::ReadVar(Box::new_in(
        ReadVarExpr { name: Ident::from(class_name.as_str()), source_span: None },
        &&allocator,
    ));

    // Build decorators array: [{ type: DecoratorClass, args: [...] }]
    let decorator_ref = decorator;
    let decorators_expr = core_build_decorator_metadata_array(
        &allocator,
        &[decorator_ref],
        Some(&source),
        None,
        None,
        None,
        Some(&string_consts),
    );

    // Build constructor parameters metadata
    // This standalone API doesn't have full transform pipeline context (constructor deps
    // and namespace registry), so imported types won't get namespace prefixes.
    // The full transform_angular_file pipeline handles namespace prefixes correctly.
    let mut namespace_registry = oxc_angular_compiler::NamespaceRegistry::new(&allocator);
    let empty_import_map = oxc_angular_compiler::ImportMap::default();
    let ctor_params_expr = core_build_ctor_params_metadata(
        &allocator,
        class,
        None,
        &mut namespace_registry,
        &empty_import_map,
        Some(&source),
        Some(&string_consts),
    );

    // Build property decorators metadata.
    let prop_decorators_expr = core_build_prop_decorators_metadata(
        &allocator,
        class,
        Some(&source),
        &mut namespace_registry,
        Some(&string_consts),
    );

    // Create R3ClassMetadata
    let metadata = R3ClassMetadata {
        r#type: type_expr,
        decorators: decorators_expr,
        ctor_parameters: ctor_params_expr,
        prop_decorators: prop_decorators_expr,
    };

    // Compile to output expression
    let result = compile_class_metadata(
        &allocator,
        namespace_registry.angular_core_ns().as_str(),
        &metadata,
    );

    // Emit to JavaScript
    let emitter = JsEmitter::new();
    let code = emitter.emit_expression(&result);

    ClassMetadataNapiCompileResult { code, errors: vec![] }
}

/// Task for async class metadata compilation.
pub struct CompileClassMetadataTask {
    source: String,
    file_path: String,
    class_name: String,
    decorator_type: String,
}

#[napi]
impl Task for CompileClassMetadataTask {
    type JsValue = ClassMetadataNapiCompileResult;
    type Output = ClassMetadataNapiCompileResult;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        read_guarded(&self.source, || {
            compile_class_metadata_sync(
                self.source.clone(),
                self.file_path.clone(),
                self.class_name.clone(),
                self.decorator_type.clone(),
            )
        })
    }

    fn resolve(&mut self, _: napi::Env, result: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(result)
    }
}

/// Compile class metadata for an Angular decorated class (async).
///
/// Runs on a worker thread.
#[napi]
pub fn compile_class_metadata(
    source: String,
    file_path: String,
    class_name: String,
    decorator_type: String,
) -> AsyncTask<CompileClassMetadataTask> {
    AsyncTask::new(CompileClassMetadataTask { source, file_path, class_name, decorator_type })
}

/// Find the Angular decorator `decorator_name` on a class. `Component`,
/// `Directive`, `Pipe`, `Injectable` and `NgModule` count only when imported from
/// `@angular/core` (under any alias, or through a namespace import), like the
/// compiler; any other name (`Service`) is matched by name.
fn find_angular_decorator<'a>(
    decorators: &'a [oxc_ast::ast::Decorator<'a>],
    decorator_name: &str,
    string_consts: &oxc_angular_compiler::StringConsts<'_>,
) -> Option<&'a oxc_ast::ast::Decorator<'a>> {
    if matches!(decorator_name, "Component" | "Directive" | "Pipe" | "Injectable" | "NgModule") {
        return oxc_angular_compiler::find_angular_class_decorator(
            decorators,
            decorator_name,
            string_consts,
        );
    }
    decorators.iter().find(|d| {
        match &d.expression {
            oxc_ast::ast::Expression::CallExpression(call) => match &call.callee {
                // Direct call: @Service()
                oxc_ast::ast::Expression::Identifier(id) => id.name == decorator_name,
                // Namespaced: @ng.Service() or @core.Service()
                oxc_ast::ast::Expression::StaticMemberExpression(member) => {
                    member.property.name == decorator_name
                }
                _ => false,
            },
            // Decorator without call: @Service (rare, usually invalid)
            oxc_ast::ast::Expression::Identifier(id) => id.name == decorator_name,
            _ => false,
        }
    })
}

// =============================================================================
// Factory Compilation
// =============================================================================

/// Dependency metadata for factory injection.
///
/// Describes a constructor parameter that needs to be injected.
#[derive(Default)]
#[napi(object)]
pub struct DependencyMetadata {
    /// The token expression as a JavaScript string (e.g., "SomeService", "SOME_TOKEN").
    /// If None, the dependency is invalid and will generate `invalidFactoryDep(index)`.
    pub token: Option<String>,

    /// If this is an @Attribute injection, the literal attribute name type.
    /// Otherwise None for regular injection.
    pub attribute_name_type: Option<String>,

    /// Whether this dependency has an @Host qualifier.
    pub host: Option<bool>,

    /// Whether this dependency has an @Optional qualifier.
    pub optional: Option<bool>,

    /// Whether this dependency has an @Self qualifier.
    pub self_: Option<bool>,

    /// Whether this dependency has an @SkipSelf qualifier.
    pub skip_self: Option<bool>,
}

/// Input for compiling a factory function.
///
/// Factory functions are generated as part of directive, component, pipe,
/// injectable, and NgModule compilation. This allows direct compilation
/// of a factory function from metadata.
#[derive(Default)]
#[napi(object)]
pub struct FactoryCompileInput {
    /// The name of the class for which to generate the factory.
    pub name: String,

    /// The target type: "Component" | "Directive" | "Injectable" | "Pipe" | "NgModule".
    /// Defaults to "Injectable" if not specified.
    pub target: Option<String>,

    /// The kind of dependencies: "Valid" | "Invalid" | "None".
    /// - "Valid": Normal dependencies that can be injected.
    /// - "Invalid": One or more dependencies couldn't be resolved (generates invalidFactory).
    /// - "None": No constructor, uses inherited factory pattern.
    /// Defaults to "Valid" if not specified.
    pub deps_kind: Option<String>,

    /// Dependencies to inject in the constructor.
    /// Only used when deps_kind is "Valid".
    pub deps: Option<Vec<DependencyMetadata>>,
}

/// Result of compiling a factory function.
#[napi(object)]
pub struct FactoryNapiCompileResult {
    /// The compiled factory function as JavaScript code.
    /// Example: `function MyClass_Factory(__ngFactoryType__) { return new ... }`
    pub code: String,

    /// Compilation errors.
    pub errors: Vec<OxcError>,
}

/// Compile a factory function from the provided metadata (internal sync implementation).
fn compile_factory_impl(input: FactoryCompileInput) -> FactoryNapiCompileResult {
    use oxc_allocator::{Box, Vec as AllocVec};
    use oxc_angular_compiler::factory::{
        FactoryTarget as RustFactoryTarget, R3ConstructorFactoryMetadata, R3DependencyMetadata,
        R3FactoryDeps, R3FactoryMetadata, compile_factory_function,
    };
    use oxc_angular_compiler::output::ast::{OutputExpression, ReadVarExpr};
    use oxc_angular_compiler::output::emitter::JsEmitter;
    use oxc_str::Ident;

    let allocator = Allocator::default();

    // Parse target type
    let target = match input.target.as_deref() {
        Some("Component") => RustFactoryTarget::Component,
        Some("Directive") => RustFactoryTarget::Directive,
        Some("Injectable") | None => RustFactoryTarget::Injectable,
        Some("Pipe") => RustFactoryTarget::Pipe,
        Some("NgModule") => RustFactoryTarget::NgModule,
        Some(other) => {
            return FactoryNapiCompileResult {
                code: String::new(),
                errors: vec![OxcError::new(format!(
                    "Invalid factory target '{other}'. Valid values: Component, Directive, Injectable, Pipe, NgModule"
                ))],
            };
        }
    };

    // Create type expression for the class
    let type_expr = OutputExpression::ReadVar(Box::new_in(
        ReadVarExpr { name: Ident::from(input.name.as_str()), source_span: None },
        &&allocator,
    ));

    // Parse deps_kind and build deps
    let deps = match input.deps_kind.as_deref() {
        Some("Invalid") => R3FactoryDeps::Invalid,
        Some("None") => R3FactoryDeps::None,
        Some("Valid") | None => {
            // Build valid dependencies
            let mut dep_list = AllocVec::new_in(&&allocator);
            if let Some(deps) = &input.deps {
                for dep in deps {
                    // Use ReadVarExpr for token since WrappedNodeExpr cannot be emitted
                    let token = dep.token.as_ref().map(|t| {
                        OutputExpression::ReadVar(Box::new_in(
                            ReadVarExpr { name: Ident::from(t.as_str()), source_span: None },
                            &&allocator,
                        ))
                    });

                    // Use ReadVarExpr for attribute name type
                    let attribute_name_type = dep.attribute_name_type.as_ref().map(|a| {
                        OutputExpression::ReadVar(Box::new_in(
                            ReadVarExpr { name: Ident::from(a.as_str()), source_span: None },
                            &&allocator,
                        ))
                    });

                    dep_list.push(R3DependencyMetadata {
                        token,
                        attribute_name_type,
                        host: dep.host.unwrap_or(false),
                        optional: dep.optional.unwrap_or(false),
                        self_: dep.self_.unwrap_or(false),
                        skip_self: dep.skip_self.unwrap_or(false),
                        type_only_invalid: false,
                    });
                }
            }
            R3FactoryDeps::Valid(dep_list)
        }
        Some(other) => {
            return FactoryNapiCompileResult {
                code: String::new(),
                errors: vec![OxcError::new(format!(
                    "Invalid deps_kind '{other}'. Valid values: Valid, Invalid, None"
                ))],
            };
        }
    };

    // Build factory metadata
    let factory_name = format!("{}_Factory", input.name);
    let metadata = R3FactoryMetadata::Constructor(R3ConstructorFactoryMetadata {
        name: Ident::from(input.name.as_str()),
        type_expr: type_expr.clone_in(&allocator),
        type_decl: type_expr,
        type_argument_count: 0,
        deps,
        target,
    });

    // Compile and emit
    let result = compile_factory_function(&allocator, "i0", &metadata, &factory_name);
    let emitter = JsEmitter::new();
    let code = emitter.emit_expression(&result.expression);

    FactoryNapiCompileResult { code, errors: vec![] }
}

/// Async task for factory compilation.
pub struct CompileFactoryTask {
    input: FactoryCompileInput,
}

#[napi]
impl Task for CompileFactoryTask {
    type JsValue = FactoryNapiCompileResult;
    type Output = FactoryNapiCompileResult;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        Ok(compile_factory_impl(std::mem::take(&mut self.input)))
    }

    fn resolve(&mut self, _: napi::Env, result: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(result)
    }
}

/// Compile a factory function from the provided metadata (async).
///
/// This generates a factory function that creates instances of the class
/// with proper dependency injection. The output format depends on the
/// deps_kind parameter.
///
/// # Arguments
///
/// * `input` - The factory metadata (name, target, deps)
///
/// # Returns
///
/// A `FactoryNapiCompileResult` containing the compiled code or errors.
#[napi]
pub fn compile_factory(input: FactoryCompileInput) -> AsyncTask<CompileFactoryTask> {
    AsyncTask::new(CompileFactoryTask { input })
}

// =============================================================================
// AST-based Component Extraction
// =============================================================================

/// Result of extracting Angular component definitions from compiled JavaScript.
#[napi(object)]
pub struct ComponentExtractionResult {
    /// Const declarations like `const _c0 = [...]`, `const _c1 = [...]`, etc.
    pub consts: Vec<String>,

    /// Template functions like `function ClassName_Template(rf, ctx) {...}`.
    pub template_functions: Vec<String>,

    /// Component definition like `ClassName.ɵcmp = defineComponent(...)`.
    pub component_def: Option<String>,

    /// Factory function like `ClassName.ɵfac = function(t) {...}`.
    pub factory_def: Option<String>,
}

/// Extract Angular component definitions from compiled JavaScript output using AST parsing.
///
/// This function parses compiled Angular JavaScript and extracts specific elements
/// for a given class name:
/// - Const declarations matching `_c\d+` pattern
/// - Template functions matching `{ClassName}_*_Template`
/// - Component definition (`ClassName.ɵcmp = defineComponent(...)`)
/// - Factory function (`ClassName.ɵfac = function(t) {...}`)
///
/// # Arguments
///
/// * `source` - The compiled JavaScript source code
/// * `class_name` - The name of the component class to extract
///
/// # Returns
///
/// A `ComponentExtractionResult` containing all found elements.
///
/// # Errors
///
/// Throws when the source nests deeper than 5000 levels, or too deep for the calling
/// thread when a thread with a larger stack could not be started.
#[napi]
pub fn extract_angular_component_by_ast(
    source: String,
    class_name: String,
) -> napi::Result<ComponentExtractionResult> {
    read_guarded(&source, || read_component_definition(&source, &class_name))
}

fn read_component_definition(source: &str, class_name: &str) -> ComponentExtractionResult {
    use oxc_ast::ast::{
        AssignmentTarget, ClassElement, Expression, PropertyKey, Statement, VariableDeclarationKind,
    };
    use oxc_parser::Parser;
    use oxc_span::{GetSpan, SourceType};
    use std::collections::HashSet;

    /// Check if a name matches the _c\d+ pattern (e.g., _c0, _c1, _c123)
    fn is_const_pattern(name: &str) -> bool {
        if !name.starts_with("_c") {
            return false;
        }
        let rest = &name[2..];
        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
    }

    let allocator = Allocator::default();
    // Parse as JavaScript module
    let source_type = SourceType::mjs();

    let parser_ret = Parser::new(&allocator, source, source_type).parse();
    let program = &parser_ret.program;

    let mut consts: Vec<String> = Vec::new();
    let mut template_functions: Vec<String> = Vec::new();
    let mut component_def: Option<String> = None;
    let mut factory_def: Option<String> = None;

    // Track seen const names to avoid duplicates
    let mut seen_consts: HashSet<String> = HashSet::new();

    // Walk through all statements
    for stmt in &program.body {
        match stmt {
            // Handle variable declarations: const _c0 = [...], const _c1 = [...]
            Statement::VariableDeclaration(var_decl) => {
                // Only process const declarations
                if var_decl.kind != VariableDeclarationKind::Const {
                    continue;
                }

                for declarator in &var_decl.declarations {
                    // Get the variable name from the binding identifier
                    if let oxc_ast::ast::BindingPattern::BindingIdentifier(id) = &declarator.id {
                        let name = id.name.as_str();
                        // Check if it matches _c\d+ pattern
                        if is_const_pattern(name) && !seen_consts.contains(name) {
                            seen_consts.insert(name.to_string());
                            // Extract the full declaration using span
                            let span = var_decl.span;
                            let code = &source[span.start as usize..span.end as usize];
                            consts.push(code.to_string());
                        }
                    }
                }
            }

            // Handle function declarations: function ClassName_Template(rf, ctx) {...}
            Statement::FunctionDeclaration(func) => {
                if let Some(id) = &func.id {
                    let name = id.name.as_str();
                    // Check if function name starts with ClassName_ and ends with _Template
                    if name.starts_with(&format!("{class_name}_")) && name.ends_with("_Template") {
                        let span = func.span;
                        let code = &source[span.start as usize..span.end as usize];
                        template_functions.push(code.to_string());
                    }
                }
            }

            // Handle expression statements: ClassName.ɵcmp = ..., ClassName.ɵfac = ...
            Statement::ExpressionStatement(expr_stmt) => {
                if let Expression::AssignmentExpression(assign) = &expr_stmt.expression {
                    // Check the left side for ClassName.ɵcmp or ClassName.ɵfac
                    if let AssignmentTarget::StaticMemberExpression(member) = &assign.left {
                        // Check if the object is the class name
                        let is_target_class = match &member.object {
                            Expression::Identifier(id) => id.name.as_str() == class_name,
                            _ => false,
                        };

                        if is_target_class {
                            let prop_name = member.property.name.as_str();
                            if prop_name == "ɵcmp" && component_def.is_none() {
                                let span = expr_stmt.span;
                                let code = &source[span.start as usize..span.end as usize];
                                // Remove trailing semicolon if present
                                let code = code.trim_end_matches(';').to_string();
                                component_def = Some(code);
                            } else if prop_name == "ɵfac" && factory_def.is_none() {
                                let span = expr_stmt.span;
                                let code = &source[span.start as usize..span.end as usize];
                                // Remove trailing semicolon if present
                                let code = code.trim_end_matches(';').to_string();
                                factory_def = Some(code);
                            }
                        }
                    }
                }
            }

            // Handle class declarations for static properties
            Statement::ClassDeclaration(class) => {
                // Check if this is the target class
                let is_target_class =
                    class.id.as_ref().is_some_and(|id| id.name.as_str() == class_name);

                if is_target_class {
                    for element in &class.body.body {
                        if let ClassElement::PropertyDefinition(prop) = element {
                            // Check if it's a static property
                            if prop.r#static {
                                let prop_name = match &prop.key {
                                    PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
                                    _ => None,
                                };

                                if let Some(name) = prop_name {
                                    if name == "ɵcmp" && component_def.is_none() {
                                        // For static properties, we need to construct the assignment
                                        if let Some(value) = &prop.value {
                                            let value_span = value.span();
                                            let value_code = &source[value_span.start as usize
                                                ..value_span.end as usize];
                                            component_def =
                                                Some(format!("{class_name}.ɵcmp = {value_code}"));
                                        }
                                    } else if name == "ɵfac"
                                        && factory_def.is_none()
                                        && let Some(value) = &prop.value
                                    {
                                        let value_span = value.span();
                                        let value_code = &source
                                            [value_span.start as usize..value_span.end as usize];
                                        factory_def =
                                            Some(format!("{class_name}.ɵfac = {value_code}"));
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Handle export declarations that might contain classes
            Statement::ExportDeclaration(export) => {
                if let oxc_ast::ast::Declaration::ClassDeclaration(class) = &export.declaration {
                    let is_target_class =
                        class.id.as_ref().is_some_and(|id| id.name.as_str() == class_name);

                    if is_target_class {
                        for element in &class.body.body {
                            if let ClassElement::PropertyDefinition(prop) = element
                                && prop.r#static
                            {
                                let prop_name = match &prop.key {
                                    PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
                                    _ => None,
                                };

                                if let Some(name) = prop_name {
                                    if name == "ɵcmp" && component_def.is_none() {
                                        if let Some(value) = &prop.value {
                                            let value_span = value.span();
                                            let value_code = &source[value_span.start as usize
                                                ..value_span.end as usize];
                                            component_def =
                                                Some(format!("{class_name}.ɵcmp = {value_code}"));
                                        }
                                    } else if name == "ɵfac"
                                        && factory_def.is_none()
                                        && let Some(value) = &prop.value
                                    {
                                        let value_span = value.span();
                                        let value_code = &source
                                            [value_span.start as usize..value_span.end as usize];
                                        factory_def =
                                            Some(format!("{class_name}.ɵfac = {value_code}"));
                                    }
                                }
                            }
                        }
                    }
                }
            }

            _ => {}
        }
    }

    ComponentExtractionResult { consts, template_functions, component_def, factory_def }
}

// =============================================================================
// Build Optimizer
// =============================================================================

/// Options for the Angular build optimizer.
///
/// The optimizer applies transformations to compiled Angular code (packages such
/// as node_modules/@angular/*, and applications) to enable better tree-shaking.
#[derive(Default)]
#[napi(object)]
pub struct OptimizeOptions {
    /// Generate source maps.
    pub sourcemap: Option<bool>,

    /// Remove Angular metadata calls (`ɵsetClassMetadata`, etc.).
    /// Default: true
    pub elide_metadata: Option<bool>,

    /// Wrap Angular static members in pure IIFEs for tree-shaking.
    /// Default: true
    pub wrap_static_members: Option<bool>,

    /// Also wrap classes that TypeScript's `__decorate` helper is called for.
    /// Decorators can have side effects, so set it only for files known to have
    /// none (`sideEffects: false` in their `package.json`).
    /// Default: false
    pub wrap_decorators: Option<bool>,

    /// Add `@__PURE__` annotations to top-level calls. Any call can have side
    /// effects, so set it to false for files not known to have none.
    /// Default: true
    pub mark_pure: Option<bool>,

    /// Add `@__PURE__` annotations to top-level `new InjectionToken()`
    /// expressions, which have no side effects in any file.
    /// Default: true
    pub mark_injection_tokens: Option<bool>,

    /// Optimize TypeScript enum patterns to IIFEs.
    /// Default: true
    pub adjust_enums: Option<bool>,
}

/// Result of optimizing a compiled Angular file.
#[derive(Default)]
#[napi(object)]
pub struct OptimizeResult {
    /// The optimized code.
    pub code: String,

    /// Source map (if sourcemap option was enabled and the code changed).
    pub map: Option<String>,
}

/// Optimize an Angular package file for better tree-shaking.
///
/// This function applies the Angular build optimizer transformations to
/// pre-compiled Angular packages. It parses the JavaScript, applies the
/// enabled transformations, and generates optimized output.
///
/// ## Transformations
///
/// The optimizer applies 4 transformations:
///
/// 1. **Elide Metadata**: Remove `ɵsetClassMetadata()`, `ɵsetClassMetadataAsync()`,
///    `ɵsetClassDebugInfo()` calls
/// 2. **Adjust Static Members**: Wrap static fields (`ɵcmp`, `ɵdir`, `ɵfac`, etc.)
///    in pure IIFE for tree-shaking
/// 3. **Mark Top Level Pure**: Add `@__PURE__` annotations to top-level calls
///    (except tslib/babel helpers)
/// 4. **Adjust TypeScript Enums**: Optimize TS enum patterns to IIFEs
///
/// # Arguments
///
/// * `code` - The JavaScript source code to optimize
/// * `filename` - The filename (used for source maps and error messages)
/// * `options` - Optimization options
///
/// # Returns
///
/// An `OptimizeResult` containing the optimized code and optional source map.
///
/// # Example
///
/// ```typescript
/// import { optimizeAngularPackage } from '@oxc-angular/vite/api';
///
/// const result = await optimizeAngularPackage(
///   `let MyComponent = class MyComponent {};
///    MyComponent.ɵcmp = ɵɵdefineComponent({...});`,
///   'component.js',
///   { elideMetadata: true, wrapStaticMembers: true }
/// );
/// ```
pub fn optimize_angular_package_sync(
    code: &str,
    filename: &str,
    options: &OptimizeOptions,
) -> OptimizeResult {
    use oxc_angular_compiler::optimizer::{OptimizeOptions as RustOptimizeOptions, optimize};

    let allocator = Allocator::default();

    // Convert NAPI options to Rust options
    let rust_options = RustOptimizeOptions {
        sourcemap: options.sourcemap.unwrap_or(false),
        elide_metadata: options.elide_metadata.unwrap_or(true),
        wrap_static_members: options.wrap_static_members.unwrap_or(true),
        wrap_decorators: options.wrap_decorators.unwrap_or(false),
        mark_pure: options.mark_pure.unwrap_or(true),
        mark_injection_tokens: options.mark_injection_tokens.unwrap_or(true),
        adjust_enums: options.adjust_enums.unwrap_or(true),
    };

    let result = optimize(&allocator, code, filename, rust_options);

    OptimizeResult { code: result.code, map: result.map }
}

/// Async task for build optimization.
pub struct OptimizeAngularPackageTask {
    code: Utf16String,
    filename: String,
    options: OptimizeOptions,
}

#[napi]
impl Task for OptimizeAngularPackageTask {
    type JsValue = OptimizeResult;
    type Output = OptimizeResult;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        let code = utf8_text(&self.code);
        Ok(compile_guarded(|| optimize_angular_package_sync(&code, &self.filename, &self.options))?)
    }

    fn resolve(&mut self, _: napi::Env, result: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(result)
    }
}

/// Optimize an Angular package file for better tree-shaking (async).
///
/// Runs on a worker thread.
#[napi]
pub fn optimize_angular_package(
    code: Utf16String,
    filename: String,
    options: OptimizeOptions,
) -> AsyncTask<OptimizeAngularPackageTask> {
    AsyncTask::new(OptimizeAngularPackageTask { code, filename, options })
}

// =============================================================================
// Angular Partial Declaration Linker
// =============================================================================

/// Result of linking Angular partial declarations.
#[napi(object)]
pub struct LinkResult {
    /// The linked code.
    pub code: String,
    /// Source map (if enabled).
    pub map: Option<String>,
    /// Whether any declarations were linked, or the exports of an NgModule kept.
    pub linked: bool,
    /// The error of each declaration that can't be linked, such as a component
    /// whose template has errors or one that needs a newer Angular. That
    /// declaration is left as it is; a build should fail on them, as Angular's
    /// linker throws for them.
    pub errors: Vec<OxcError>,
    /// The declarations that need a newer Angular, with
    /// `unknownDeclarationVersionHandling: 'warn'`. They are linked.
    pub warnings: Vec<OxcError>,
}

/// Link Angular partial declarations in a JavaScript file (sync).
///
/// Processes pre-compiled Angular library code containing `ɵɵngDeclare*` calls
/// and converts them to their fully compiled equivalents (`ɵɵdefine*` calls).
///
/// This is necessary for Angular libraries published with partial compilation
/// (Angular 12+). Without linking, Angular falls back to JIT compilation
/// which requires `@angular/compiler` at runtime.
///
/// In a library that is compiled in full mode, it keeps what the NgModules
/// export, unless `omitNgModuleScope` is set. ngtsc sets that only if
/// `ngJitMode` isn't `false`, and components compiled by Oxc without
/// `staticDependencies` read it at runtime.
///
/// # Arguments
///
/// * `code` - The JavaScript source code to link
/// * `filename` - The filename (for source maps and error messages)
/// * `options` - Linker options, such as the application's Angular version
///
/// # Returns
///
/// A `LinkResult` containing the linked code. If there is nothing to link,
/// the original code is returned with `linked: false`. A
/// declaration that can't be linked is left as it is and reported in
/// `errors`.
#[napi]
pub fn link_angular_package_sync(
    code: String,
    filename: String,
    options: Option<LinkOptions>,
) -> LinkResult {
    use oxc_angular_compiler::linker::{LinkOptions as RustLinkOptions, link_with_options};

    let options = options.unwrap_or_default();
    let rust_options = RustLinkOptions {
        angular_version: options.angular_version.map(Into::into),
        sourcemap: options.sourcemap.unwrap_or(false),
        linker_jit_mode: options.linker_jit_mode.unwrap_or(false),
        omit_ng_module_scope: options.omit_ng_module_scope.unwrap_or(false),
        unknown_declaration_version_handling: options
            .unknown_declaration_version_handling
            .map_or(UnknownDeclarationVersionHandling::Error, |OneOf(handling)| handling),
    };
    let result = compile_guarded(|| {
        link_with_options(&Allocator::default(), &code, &filename, &rust_options)
    })
    .unwrap_or_else(|no_thread| {
        // The shallow output may hold partly scoped CSS: give the input back
        // unlinked, with the error.
        let diagnostic = no_thread.diagnostic();
        let mut result = no_thread.shallow;
        result.errors.insert(0, diagnostic);
        result.code.clone_from(&code);
        result.map = None;
        result.linked = false;
        result
    });

    let errors = js_errors(&filename, Source::File(&code), result.errors);
    let warnings = js_errors(&filename, Source::File(&code), result.warnings);
    LinkResult { code: result.code, map: result.map, linked: result.linked, errors, warnings }
}

/// Options for linking Angular partial declarations.
#[derive(Default)]
#[napi(object, object_to_js = false)]
pub struct LinkOptions {
    /// Angular version of the consuming application.
    ///
    /// Selects version-dependent emit such as the DOM security schema, like
    /// Angular's own linker does with the application's `@angular/compiler`.
    /// When not set, assumes the latest Angular version.
    pub angular_version: Option<AngularVersion>,

    /// Generate a source map from the linked code back to the input.
    /// Default: false
    pub sourcemap: Option<bool>,

    /// Write the lists of an NgModule for JIT compilation: `declarations`,
    /// `imports` and `exports` as arrays, unless one of them holds a forward
    /// declaration.
    /// Default: false, which writes them as functions
    pub linker_jit_mode: Option<bool>,

    /// Leave out these lists, as Angular's linker does without `linkerJitMode`, so that a bundler
    /// can drop the directives and pipes that no template uses. Only for an application that is
    /// compiled with `staticDependencies`.
    /// Default: false
    pub omit_ng_module_scope: Option<bool>,

    /// What to do about a declaration that needs a newer Angular than
    /// `angularVersion` (its `minVersion`): report an error and leave it
    /// unlinked, or link it, with a warning or without.
    /// Default: `'error'`, as in Angular's linker
    #[napi(ts_type = "'ignore' | 'warn' | 'error'")]
    pub unknown_declaration_version_handling: Option<OneOf<UnknownDeclarationVersionHandling>>,
}

/// Async task for Angular linking.
pub struct LinkAngularPackageTask {
    code: Utf16String,
    filename: String,
    options: Option<LinkOptions>,
}

#[napi]
impl Task for LinkAngularPackageTask {
    type JsValue = LinkResult;
    type Output = LinkResult;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        Ok(link_angular_package_sync(
            utf8_text(&self.code),
            std::mem::take(&mut self.filename),
            self.options.take(),
        ))
    }

    fn resolve(&mut self, _: napi::Env, result: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(result)
    }
}

/// Link Angular partial declarations in a JavaScript file (async).
///
/// This is the async version of `linkAngularPackageSync`. Use this when
/// linking packages in a non-blocking context.
#[napi]
pub fn link_angular_package(
    code: Utf16String,
    filename: String,
    options: Option<LinkOptions>,
) -> AsyncTask<LinkAngularPackageTask> {
    AsyncTask::new(LinkAngularPackageTask { code, filename, options })
}

// =============================================================================
// Browser transform (TypeScript and async downleveling for zone.js)
// =============================================================================

/// Options for `transformForBrowser`.
#[napi(object)]
#[derive(Default)]
pub struct BrowserTransformOptions {
    /// Generate a source map (default: false)
    pub sourcemap: Option<bool>,
    /// `async`/`await`, async generators and `for await` as generators, for zone.js (default: true)
    pub downlevel_async: Option<bool>,
}

/// Result of `transformForBrowser`.
#[napi(object)]
pub struct BrowserTransformResult {
    /// The transformed code; empty when there are errors.
    pub code: String,
    /// Source map (if the `sourcemap` option was enabled).
    pub map: Option<String>,
    /// Parse and transform errors.
    pub errors: Vec<OxcError>,
}

/// TypeScript stripped as `tsc` does it with Angular's settings (`experimentalDecorators`,
/// `useDefineForClassFields: false`, target ES2022) and `async` downleveled to generators, which zone.js needs;
/// JavaScript gets only the downleveling. Runtime helpers are imported from `@oxc-project/runtime`.
///
/// # Errors
///
/// Throws when the source nests too deep for the calling thread and a thread with a
/// larger stack could not be started.
#[napi]
pub fn transform_for_browser_sync(
    code: String,
    filename: String,
    options: Option<BrowserTransformOptions>,
) -> napi::Result<BrowserTransformResult> {
    use oxc_angular_compiler::browser::{
        BrowserTransformOptions as RustOptions, transform_for_browser,
    };

    let options = options.unwrap_or_default();
    let options = RustOptions {
        sourcemap: options.sourcemap.unwrap_or(false),
        downlevel_async: options.downlevel_async.unwrap_or(true),
    };
    let result = compile_guarded(|| {
        transform_for_browser(&Allocator::default(), &code, &filename, &options)
    })?;
    Ok(BrowserTransformResult {
        code: result.code,
        map: result.map,
        errors: js_errors(&filename, Source::File(&code), result.errors),
    })
}

pub struct TransformForBrowserTask {
    code: Utf16String,
    filename: String,
    options: Option<BrowserTransformOptions>,
}

#[napi]
impl Task for TransformForBrowserTask {
    type JsValue = BrowserTransformResult;
    type Output = BrowserTransformResult;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        transform_for_browser_sync(
            utf8_text(&self.code),
            std::mem::take(&mut self.filename),
            self.options.take(),
        )
    }

    fn resolve(&mut self, _: napi::Env, result: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(result)
    }
}

/// `transformForBrowserSync` on a worker thread
#[napi]
pub fn transform_for_browser(
    code: Utf16String,
    filename: String,
    options: Option<BrowserTransformOptions>,
) -> AsyncTask<TransformForBrowserTask> {
    AsyncTask::new(TransformForBrowserTask { code, filename, options })
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// Makes `compile_guarded` act as if its thread could not start.
        pub(super) static NO_COMPILE_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn without_compile_thread<R>(f: impl FnOnce() -> R) -> R {
        NO_COMPILE_THREAD.set(true);
        let value = f();
        NO_COMPILE_THREAD.set(false);
        value
    }

    const NO_THREAD: &str = "a thread with a larger stack could not be started";

    /// CSS rules nested deeper than `INLINE_DEPTH_LIMITS.css`.
    fn deep_css() -> String {
        let depth = INLINE_DEPTH_LIMITS.css + 10;
        ".a {".repeat(depth) + &"}".repeat(depth)
    }

    fn transform(css: &str) -> TransformResult {
        let source = format!(
            "import {{ Component }} from '@angular/core';\n\
             @Component({{ selector: 'x-a', template: '<p></p>', styles: [`{css}`] }})\n\
             export class A {{}}\n"
        );
        let mut task = TransformAngularFileTask {
            source: Utf16String(source.into()),
            filename: "a.component.ts".to_string(),
            options: RustTransformOptions::default(),
            resolved_resources: None,
        };
        task.compute().unwrap()
    }

    #[test]
    fn reads_utf16_as_utf8() {
        // Each character at each place of a block, and across two of them.
        for text in ["a", "é", "\u{275}", "😀", "a😀\u{275}b"] {
            for before in 0..130 {
                let text = "x".repeat(before) + &text.repeat(40) + &"y".repeat(70);
                let units: Vec<u16> = text.encode_utf16().collect();
                assert_eq!(utf8_text(&units), text);
            }
        }
        // Lone surrogates, as V8 converts them.
        for unit in [0xD83D, 0xDE00] {
            for before in 0..70 {
                let mut units = vec![u16::from(b'x'); before];
                units.extend([unit; 3]);
                units.extend([u16::from(b'y'); 70]);
                let expected = "x".repeat(before) + "\u{FFFD}\u{FFFD}\u{FFFD}" + &"y".repeat(70);
                assert_eq!(utf8_text(&units), expected);
            }
        }
    }

    #[test]
    fn encapsulate_style_reports_a_missing_thread() {
        let css = deep_css();
        // Scoped on the thread with a large stack: every rule.
        let scoped = encapsulate_style(css.clone(), "abc".to_string(), None).unwrap();
        assert_eq!(scoped, rust_encapsulate_style_for_version(&css, "abc", None));
        assert!(!scoped.contains(".a {"), "{scoped}");
        // Without it, the rules below the inline limit would stay as written.
        let error =
            without_compile_thread(|| encapsulate_style(css, "abc".to_string(), None)).unwrap_err();
        assert!(error.reason.contains(NO_THREAD), "{}", error.reason);
        // CSS within the limit needs no thread.
        let css = ".a { .b {} }".to_string();
        let shallow = without_compile_thread(|| encapsulate_style(css.clone(), "abc".into(), None));
        assert_eq!(shallow.unwrap(), rust_encapsulate_style_for_version(&css, "abc", None));
    }

    #[test]
    fn minify_component_style_reports_a_missing_thread() {
        let css = deep_css();
        assert!(minify_component_style(css.clone(), None, None, None).is_ok());
        let error =
            without_compile_thread(|| minify_component_style(css, None, None, None)).unwrap_err();
        assert!(error.reason.contains(NO_THREAD), "{}", error.reason);
    }

    #[test]
    fn transform_reports_a_missing_thread() {
        let css = deep_css();
        let scoped = transform(&css);
        assert!(scoped.errors.is_empty(), "{:?}", scoped.errors[0].message);
        // The ɵcmp styles scope every rule (the class metadata keeps them as written).
        let all_scoped = ".a[_ngcontent-%COMP%] {".repeat(INLINE_DEPTH_LIMITS.css + 10);
        assert!(scoped.code.contains(&all_scoped), "{}", scoped.code);
        // Without the thread: the error, and no code (it would be partly scoped).
        let shallow = without_compile_thread(|| transform(&css));
        assert!(shallow.errors[0].message.contains(NO_THREAD), "{}", shallow.errors[0].message);
        assert_eq!(shallow.code, "");
        assert_eq!(shallow.map, None);
        // Within the limit, the same output as with a thread.
        let css = ".a { .b {} }";
        let within = without_compile_thread(|| transform(css));
        assert!(within.errors.is_empty());
        assert_eq!(within.code, transform(css).code);
    }

    #[test]
    fn link_reports_a_missing_thread() {
        let css = deep_css();
        let code = format!(
            "import * as i0 from '@angular/core';\n\
             export class A {{}}\n\
             A.ɵcmp = i0.ɵɵngDeclareComponent({{ minVersion: '14.0.0', version: '22.3.0', \
             ngImport: i0, type: A, selector: 'x-a', template: '<p></p>', isInline: true, \
             styles: [`{css}`] }});\n"
        );
        let link = || link_angular_package_sync(code.clone(), "a.mjs".into(), None);
        let linked = link();
        assert!(linked.errors.is_empty(), "{:?}", linked.errors[0].message);
        assert!(linked.linked);
        let all_scoped = ".a[_ngcontent-%COMP%] {".repeat(INLINE_DEPTH_LIMITS.css + 10);
        assert!(linked.code.contains(&all_scoped), "{}", linked.code);
        // Without the thread: the error, and the input back unlinked.
        let shallow = without_compile_thread(link);
        assert!(shallow.errors[0].message.contains(NO_THREAD), "{}", shallow.errors[0].message);
        assert!(!shallow.linked);
        assert_eq!(shallow.code, code);
        assert_eq!(shallow.map, None);
    }

    #[test]
    fn hmr_styles_report_a_missing_thread() {
        // A flat template: only the styles nest deeper than the inline limit.
        let compile = || {
            compile_for_hmr_sync(
                "<p></p>".into(),
                "A".into(),
                "a.ts".into(),
                Some(vec![deep_css()]),
                None,
            )
        };
        let compiled = compile();
        assert!(compiled.errors.is_empty(), "{:?}", compiled.errors[0].message);
        let all_scoped = ".a[_ngcontent-%COMP%] {".repeat(INLINE_DEPTH_LIMITS.css + 10);
        assert!(compiled.hmr_module.contains(&all_scoped), "{}", compiled.hmr_module);
        let shallow = without_compile_thread(compile);
        assert!(shallow.errors[0].message.contains(NO_THREAD), "{}", shallow.errors[0].message);
        assert_eq!(shallow.hmr_module, "");
    }

    #[test]
    fn deep_template_reports_a_missing_thread() {
        let depth = INLINE_DEPTH_LIMITS.template + 10;
        let template = "<div>".repeat(depth) + &"</div>".repeat(depth);
        let compile = || compile_template_sync(template.clone(), "A".into(), "a.html".into(), None);
        let compiled = compile();
        assert!(compiled.errors.is_empty(), "{:?}", compiled.errors[0].message);
        assert_ne!(compiled.code, "");
        let shallow = without_compile_thread(compile);
        assert_eq!(shallow.code, "");
        assert!(shallow.errors[0].message.contains(NO_THREAD), "{}", shallow.errors[0].message);
    }
}
