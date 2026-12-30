//! Angular file transformation.
//!
//! This module provides the main entry point for transforming TypeScript files
//! containing Angular components into compiled JavaScript.

use std::collections::HashMap;

use std::fmt::Write as _;
use std::path::Path;
use std::rc::Rc;

use oxc_allocator::{Allocator, FromIn, TakeIn, Vec as OxcVec};
use oxc_ast::ast::{
    Declaration, ExportDefaultDeclarationKind, Expression, ImportDeclarationSpecifier,
    ImportOrExportKind, ModuleExportName, ObjectPropertyKind, Program, PropertyKey, Statement,
};
use oxc_diagnostics::{LabeledSpan, OxcDiagnostic, Severity};
use oxc_parser::Parser;
use oxc_sourcemap::{SourceMap, Token};
use oxc_span::{GetSpan, SourceType, Span};
use oxc_str::Ident;

use crate::r3::CORE;
use crate::util::LineIndex;
use crate::util::lone_surrogate::{Piece, js_str_to_str, pieces};
use crate::util::print_program::print_program;
use indexmap::IndexMap;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::optimizer::{
    Edit, EditedSource, apply_edits, apply_edits_with_map_files, apply_edits_with_sourcemap,
};

use super::class_errors::{
    LocalImports, is_standalone_component, is_standalone_declarable, report_circular,
    run_time_error, standalone_import_errors,
};
#[cfg(feature = "cross_file_elision")]
use super::cross_file_elision::{CompiledFile, CrossFileAnalyzer, ImportedKind};
use super::decorator::{
    MissingResource, collect_angular_decorator_spans, component_errors, extract_component_metadata,
    find_component_decorator, resource_not_found_errors,
};
#[cfg(feature = "cross_file_elision")]
use super::decorator_errors::ListEntry;
use super::decorator_errors::{
    ReadForeign, directive_argument_error, find_service_decorator, injectable_error,
    ng_module_errors, pipe_error, primary_decorator, service_error, strict_standalone_error,
    undecorated_class_error,
};
#[cfg(feature = "cross_file_elision")]
use super::decorator_metadata::DecoratorMetadata;
use super::deferred_imports::{
    DeferredFile, DeferredScope, DeferredUses, UseCheck, deferred_scope, eager_uses,
};
use super::definition::{const_value_to_expression, generate_component_definitions};
#[cfg(feature = "cross_file_elision")]
use super::forwarded_lists::unread_list_warnings;
use super::hoist::{collect_hoist_edits, program_has_angular_decorated_class};
use super::host_directive_errors::{FileInfo, host_directive_errors};
use super::import_elision::{ImportElisionAnalyzer, import_elision_edits};
use super::metadata::{
    AngularVersion, ComponentMetadata, ComponentScopes, HostMetadata, ImportRef, TemplateDependency,
};
#[cfg(feature = "cross_file_elision")]
use super::metadata::{
    ComponentScope, ImportedName, ModuleExports, ScopeClass, ScopeClassUse, ScopeEntry, ScopeKind,
    ScopedComponent,
};
use super::namespace_registry::{FileNames, NamespaceRegistry};
use super::scope_errors::{ModuleScopes, provider_errors};
use super::signal_debug_name;
#[cfg(feature = "cross_file_elision")]
use super::static_scope::ModuleScope;
use super::static_scope::{Namer, StaticScope};
use crate::ast::r3::{
    R3BoundAttribute, R3BoundEvent, R3ContentBlock, R3Node, R3Visitor, SecurityContext, visit_all,
};
use crate::class_debug_info::ClassLines;
use crate::class_metadata::{
    R3ClassMetadata, build_ctor_params_metadata_in, build_decorator_metadata_array,
    build_prop_decorators_metadata_in, compile_class_metadata, compile_component_class_metadata,
    duplicate_decorated_members_error,
};
use crate::diagnostics::{
    ErrorCode, PARSER_ERROR, add_guide_links, ng_error, with_parser_position,
};
use crate::directive::collect_string_consts;
use crate::directive::{
    CtorScope, FailedClasses, R3QueryMetadata, StrictScope, create_content_queries_function,
    create_view_queries_function, decorator_io_errors, directive_flag_error, extract_class_queries,
    extract_directive_metadata, find_directive_decorator, generate_directive_definitions,
    host_directives_error, inherited_ctor, inherited_ctor_errors, injectable_param_token_error,
    param_decorator_errors, param_token_error, parse_host_property_name, selector_syntax_error,
};
use crate::dts;
use crate::hmr::{HmrForm, HmrFunctionParameters, HmrReads, top_level_names};
use crate::injectable::{
    extract_injectable_metadata_in, find_injectable_decorator,
    generate_injectable_definition_from_decorator,
};
use crate::ng_module::module_with_providers::NestedNames;
use crate::ng_module::{
    extract_ng_module_metadata_in, find_ng_module_decorator, generate_full_ng_module_definition,
};
use crate::output::ast::{
    ArrowFunctionBody, ArrowFunctionExpr, DeclareFunctionStmt, DeclareVarStmt, FunctionExpr,
    LiteralValue, OutputAstBuilder, OutputExpression, OutputStatement, RawSourceExpr, ReadPropExpr,
    ReadVarExpr, RecursiveOutputAstVisitor, StmtModifier,
};
use crate::output::emitter::JsEmitter;
use crate::output::source_map::{ClassNames, EmittedCode, MapFiles, file_span, host_bindings_span};
use crate::parser::expression::BindingParser;
use crate::parser::html::{HtmlParser, remove_whitespaces};
use crate::parser::{
    InterpolationMarkers, ParseTemplateOptions, TemplateSyntax, source_fits, too_deep_source,
};
use crate::pipe::{
    extract_pipe_metadata_in, find_pipe_decorator, generate_full_pipe_definition_from_decorator,
};
use crate::pipeline::compilation::{DeferBlockDepsEmitMode, TemplateCompilationMode};
use crate::pipeline::constant_pool::{
    ConstantPool, InheritedFixup, PooledConstantKind, SharedPool, is_long_string_literal,
};
use crate::pipeline::emit::{
    HostBindingCompilationResult, compile_host_bindings, compile_template,
    declare_pooled_constants_from,
};
use crate::pipeline::ingest::{
    HostBindingInput, IngestOptions, ingest_component, ingest_component_with_options,
    ingest_host_binding_with_version,
};
use crate::service::{extract_service_metadata, generate_service_definition_from_decorator};
use crate::transform::HtmlToR3Transform;
use crate::transform::html_to_r3::{RawLiteral, TransformOptions as R3TransformOptions};

/// Options for Angular file transformation.
#[derive(Debug, Clone)]
pub struct TransformOptions {
    /// Generate source maps.
    pub sourcemap: bool,

    /// Enable JIT (Just-In-Time) compilation mode.
    /// When true, generates code compatible with JIT compilation.
    pub jit: bool,

    /// Enable HMR (Hot Module Replacement) support.
    /// When true, generates HMR initialization and update code.
    pub hmr: bool,

    /// With [`Self::hmr`], also compile each component's template on its own
    /// for [`TransformResult::template_updates`]. When false, the map still has
    /// an entry for each component, with an empty value, and the template is
    /// compiled once. True by default.
    pub hmr_template_code: bool,

    /// Enable advanced optimizations.
    /// When true, applies additional optimizations like constant folding.
    pub advanced_optimizations: bool,

    /// i18n message ID strategy.
    ///
    /// When true (default), uses external message IDs for Closure Compiler
    /// variable naming (MSG_EXTERNAL_abc123$$SUFFIX).
    /// When false, uses file-based naming (MSG_SUFFIX_0).
    pub i18n_use_external_ids: bool,

    /// Angular core version for version-conditional behavior.
    ///
    /// When set, used to determine defaults like:
    /// - `standalone`: defaults to `false` for v18 and earlier, `true` for v19+
    ///
    /// When `None`, assumes latest Angular version (v19+ behavior).
    pub angular_version: Option<AngularVersion>,

    /// Override for the `legacyOptionalChaining` Angular compiler option.
    ///
    /// Controls how the safe-navigation operator (`?.`) in template expressions is
    /// emitted. When `Some(true)`, always uses the legacy `== null ? null` ternary;
    /// when `Some(false)`, always emits native optional chaining (yielding
    /// `undefined`). When `None`, the default is derived from `angular_version`
    /// (legacy for < v22, modern for >= v22, legacy when the version is unknown).
    ///
    /// See `angular/angular@2896c93cc1`.
    pub legacy_optional_chaining: Option<bool>,

    // Component metadata overrides for template-only compilation.
    // These allow the build tool to pass component metadata when compiling
    // templates in isolation (e.g., for testing or compare tool).
    /// Override the CSS selector for the component.
    pub selector: Option<String>,

    /// Override the standalone flag for the component.
    pub standalone: Option<bool>,

    /// Override the view encapsulation mode.
    pub encapsulation: Option<super::metadata::ViewEncapsulation>,

    /// Override the change detection strategy.
    pub change_detection: Option<super::metadata::ChangeDetectionStrategy>,

    /// Project-wide `preserveWhitespaces` (`angularCompilerOptions`): the
    /// default for components whose decorator does not set it. The
    /// template-only compiles (`compile_template_to_js_with_options`,
    /// `compile_template_for_hmr`) use it as the template's value.
    pub preserve_whitespaces: Option<bool>,

    /// Host bindings metadata for the component.
    /// Contains property bindings, attribute bindings, and event listeners.
    pub host: Option<HostMetadataInput>,

    /// Enable cross-file import elision analysis.
    ///
    /// When true, resolves imports to source files to check if exports are type-only.
    /// This improves import elision accuracy by detecting interfaces and type aliases
    /// in external files.
    ///
    /// **Note**: This is intended for compare tests only. In production, bundlers
    /// like rolldown handle import elision as part of their tree-shaking process.
    #[cfg(feature = "cross_file_elision")]
    pub cross_file_elision: bool,

    /// Evaluate decorator metadata values imported from other files
    /// (`@Directive({inputs: INPUTS})`, `@Input(OPTS)`, ...), the way ngtsc's
    /// program-wide checker does.
    ///
    /// When true, imported bindings in evaluated positions resolve to their
    /// exporting file's value — following re-exports, `export *` chains and
    /// `const` chains across files, and what a declaration file (of a package
    /// too) declares. A value that can't be resolved or read statically is
    /// ngtsc's `NG1010` error. When false, metadata that needs the value of an
    /// import is an error of its own.
    ///
    /// Files read this way are reported in `TransformResult::dependencies`.
    /// Uses `base_dir`/`tsconfig_path` for module resolution, like
    /// `cross_file_elision`.
    #[cfg(feature = "cross_file_elision")]
    pub resolve_imported_values: bool,

    /// List the directives and pipes that a template uses in the definition of its component, as
    /// ngtsc's full compilation does, and have the file of an NgModule set those of the components
    /// that it declares in other files (`ɵɵsetComponentScope`), whose templates it reads from the
    /// disk.
    ///
    /// Without it, `ɵɵgetComponentDepsFactory` finds them at run time, as in ngtsc's local
    /// compilation: all that `imports` names and the NgModules in it export stays in the bundle,
    /// and the linker has to keep these exports (see [`LinkOptions::omit_ng_module_scope`]).
    /// A component whose scope can't be read still does. Its file, or that of its NgModule, then
    /// sets what the NgModules export, as far as that is known, and there is a warning for the
    /// others.
    ///
    /// Only for full compilation without HMR and JIT. Needs [`Self::resolve_imported_values`].
    ///
    /// [`LinkOptions::omit_ng_module_scope`]: crate::linker::LinkOptions::omit_ng_module_scope
    #[cfg(feature = "cross_file_elision")]
    pub static_dependencies: bool,

    /// Base directory for module resolution.
    ///
    /// Used when `cross_file_elision` is enabled to resolve relative imports.
    /// Defaults to the directory containing the source file if not specified.
    #[cfg(feature = "cross_file_elision")]
    pub base_dir: Option<std::path::PathBuf>,

    /// Path to tsconfig.json for path aliases.
    ///
    /// Used when `cross_file_elision` is enabled to resolve path aliases
    /// defined in tsconfig.json (e.g., `@app/*` -> `src/app/*`), and its
    /// `baseUrl` and `customConditions`, following `extends`. Under a
    /// tsconfig that lists `references`, the referenced project that
    /// includes the file is used. A tsconfig that can't be found, read or
    /// parsed is ignored. With `cross_file_elision` or
    /// `resolve_imported_values`, its `lib` and `target` also tell whether
    /// `Iterator` has a value (es2025, esnext), and its
    /// `emitDecoratorMetadata` applies to the classes lowered for JIT and to
    /// the constructors of [`Self::use_define_for_class_fields`].
    #[cfg(feature = "cross_file_elision")]
    pub tsconfig_path: Option<std::path::PathBuf>,

    /// `fileReplacements`, as in `angular.json`: absolute path of a replaced
    /// file -> absolute path of the file that replaces it.
    ///
    /// When the cross-file analysis (`resolve_imported_values`,
    /// `cross_file_elision`) resolves a module to a replaced file, it reads
    /// the replacement instead, like the Angular CLI's compiler host: its
    /// values, its own imports (resolved from its directory) and its
    /// `const enum`s. The replacement, not the original, is then reported in
    /// `TransformResult::dependencies`. One level only: a replacement is not
    /// replaced again.
    #[cfg(feature = "cross_file_elision")]
    pub file_replacements: Option<HashMap<std::path::PathBuf, std::path::PathBuf>>,

    /// Share what the cross-file analysis (`resolve_imported_values`,
    /// `cross_file_elision`) finds with the other files compiled with the
    /// same cache: the files modules lead to, and what they hold.
    ///
    /// Without one, each file finds it again, and sees every change on disk.
    /// With one, the caller clears it when a file changes.
    #[cfg(feature = "cross_file_elision")]
    pub module_cache: Option<super::cross_file_elision::ModuleCache>,

    /// Resolved import paths for host directives and other imports.
    ///
    /// Maps local identifier name (e.g., "AriaDisableDirective") to the resolved
    /// module path (e.g., "../a11y/aria-disable.directive").
    ///
    /// This is used to override barrel export paths with actual file paths.
    /// When an identifier is found in this map, the resolved path is used
    /// instead of the original import declaration's source.
    ///
    /// Example:
    /// ```text
    /// // Original import uses barrel export:
    /// import { AriaDisableDirective } from '../a11y';
    ///
    /// // resolved_imports maps to actual file:
    /// { "AriaDisableDirective": "../a11y/aria-disable.directive" }
    /// ```
    pub resolved_imports: Option<HashMap<String, String>>,

    /// Emit setClassMetadata() calls for TestBed support.
    ///
    /// When true, generates `ɵɵsetClassMetadata()` calls wrapped in
    /// `(typeof ngDevMode === "undefined" || ngDevMode) && …`. Production bundles
    /// tree-shake the guarded call. Preserves original decorator information for
    /// TestBed's recompilation APIs.
    ///
    /// Default: true — matches `ngc`, which always emits class metadata.
    pub emit_class_metadata: bool,

    /// Have the runtime read the classes that `ɵsetClassMetadata` and `ɵɵsetNgModuleScope` name
    /// when it needs them. The arguments of the decorators are getters then
    /// (`get args() { return [...]; }`), and the lists of the scope functions.
    ///
    /// Of two files that import each other, the first one to run may name a class of the other that
    /// does not exist yet. ngtsc reads it at once, which goes well in the bundle of a dev build:
    /// it is `undefined` there, and only TestBed reads it. Where each file is a module of its own,
    /// as with a dev server, it is an error, and the runtime reads the scope of what Oxc compiles.
    ///
    /// With [`Self::static_dependencies`], the lists of a scope that the runtime reads are
    /// functions anyway. No effect on partial compilation. Default: false
    pub lazy_class_references: bool,

    /// Minify final component styles before emitting them into `styles: [...]`.
    ///
    /// This runs after Angular style encapsulation, so it applies to the same
    /// final CSS strings that are embedded in component definitions.
    pub minify_component_styles: bool,

    /// The browsers minified component styles have to work in.
    ///
    /// Default: `None`, the latest browsers.
    pub component_style_targets: Option<crate::styles::StyleTargets>,

    /// The build tool preprocesses inline styles, too: what it made of those it knows.
    ///
    /// Only the compiler sees all inline styles (constants, `<style>` elements in templates), so
    /// it lists the ones it finds and that are not here, in
    /// [`TransformResult::unprocessed_styles`]. The tool can process those and compile again.
    ///
    /// Default: `None`, inline styles are plain CSS.
    pub processed_styles: Option<Vec<ProcessedStyle>>,

    /// Selects between full Ivy emit (`ɵɵdefine*`) and partial-declaration
    /// emit (`ɵɵngDeclare*`).
    ///
    /// `Full` (default) targets applications; `Partial` targets library
    /// builds, where consumers run the linker to expand declarations.
    pub compilation_mode: crate::CompilationMode,

    /// Angular's `enableI18nLegacyMessageIdFormat` compiler option: write each i18n
    /// message's legacy ids in its `$localize` metadata
    /// (`:@@custom␟<sha1>␟<decimal>:text`), for translation files keyed by legacy ids.
    ///
    /// Default: `false`, as in the `tsconfig.json` that `ng new` generates. ngtsc itself
    /// defaults to `true` when the option is not set.
    pub enable_i18n_legacy_message_id_format: bool,

    /// Angular's `i18nPreserveWhitespaceForLegacyExtraction` compiler option. When `false`,
    /// message ids are computed on the message without insignificant whitespace, as `ng
    /// extract-i18n` does with the option, so that they do not change with the formatting of the
    /// template.
    ///
    /// Default: `true`, as in ngtsc.
    pub i18n_preserve_whitespace_for_legacy_extraction: bool,

    /// Angular's `i18nNormalizeLineEndingsInICUs` compiler option: read `\r\n` in the switch value
    /// of an ICU of a `templateUrl` file as `\n`, as everywhere else in a template. It changes the
    /// ids of the messages with such an ICU. An inline template is always read that way.
    ///
    /// Default: `false`, as in ngtsc.
    pub i18n_normalize_line_endings_in_icus: bool,

    /// ngtsc's `externalRuntimeStyles` option, for a development server that serves the stylesheets:
    /// the files of `styleUrl`, `styleUrls` and the template's `<link rel="stylesheet">`s are not
    /// read. The component names them, resolved against its file, in
    /// `ɵɵExternalStylesFeature`, and the runtime loads them. Inline styles stay in the component.
    ///
    /// Default: `false`, as in ngtsc.
    pub external_runtime_styles: bool,

    /// Angular's `onlyExplicitDeferDependencyImports` compiler option: `@defer` loads only the
    /// classes of `deferredImports` with a dynamic `import()`, none of `imports`.
    ///
    /// Default: `false`, as in ngtsc.
    pub only_explicit_defer_dependency_imports: bool,

    /// Angular's `forbidOrphanComponents` compiler option: every component's
    /// `ɵsetClassDebugInfo` call gets `forbidOrphanRendering: true`, so that in dev
    /// mode (with JIT support) the runtime throws NG0981 when a non-standalone
    /// component is rendered before its NgModule was loaded.
    ///
    /// Full mode only, like ngtsc: partial output has no class debug info. Default:
    /// `false`, as in ngtsc (`!!options.forbidOrphanComponents`).
    pub forbid_orphan_components: bool,

    /// Angular's `enableTemplateSourceLocations` compiler option: end each
    /// view's create block with `ɵɵattachSourceLocations(path, [[slot, offset,
    /// line, column], ...])`, which writes a `data-ng-source-location`
    /// attribute on each element. The call is not dev-mode guarded, so it
    /// also runs in production.
    ///
    /// Needs `root_dirs`: with no root, nothing is emitted. Full compilation
    /// only (the linker always turns it off), and Angular 19.1 or later.
    ///
    /// Default: `false`, as in ngtsc.
    pub enable_template_source_locations: bool,

    /// The TypeScript/Angular `rootDirs` option: the project roots that
    /// paths in the output are made relative to, as ngtsc's
    /// `getProjectRelativePath` does. Relative entries resolve against the
    /// working directory.
    ///
    /// When set, `ɵsetClassDebugInfo`'s `filePath` is the component file
    /// relative to the first root that contains it (left out when none
    /// does), and `ɵɵattachSourceLocations` can name its template. The names of
    /// `goog.getMsg` messages (`MSG_EXTERNAL_<id>$$SRC_APP_TS_0`) contain the
    /// shortest path relative to a root.
    ///
    /// Default: `None`, which keeps `filePath` as the path given to the
    /// transform. ngtsc instead falls back to `rootDir`, then the working
    /// directory.
    pub root_dirs: Option<Vec<String>>,

    /// TypeScript's `useCaseSensitiveFileNames` (`ts.sys`): whether the file
    /// system tells `App.ts` from `app.ts`. When `false` (macOS and Windows
    /// by default), the paths made relative to `root_dirs` are compared and
    /// written in lowercase, as ngtsc's `getCanonicalFileName` does:
    /// `ɵsetClassDebugInfo`'s `filePath` and the `ɵɵattachSourceLocations`
    /// path. The HMR id and import paths keep their case, as in ngtsc.
    ///
    /// Default: `true`, which keeps the case (and the only safe value
    /// without a file system to check, as in wasm).
    pub use_case_sensitive_file_names: bool,

    /// Angular's `strictInjectionParameters` compiler option: report NG2003
    /// ("No suitable injection token") for a concrete `@Injectable` whose
    /// constructor has a parameter with no DI token, unless its metadata has
    /// a `useValue`, `useExisting`, `useClass` or `useFactory` key. Without
    /// it the factory is `ɵɵinvalidFactory()`. It also reports NG2016 for a
    /// concrete `@Injectable`, `@Component` or `@Directive` with no
    /// constructor of its own whose decorated base has such a parameter. The
    /// NG2016 check follows base classes declared in the same file, and, with
    /// `resolve_imported_values` (feature `cross_file_elision`), base classes
    /// imported from another file too, read where they are declared: through
    /// re-exports, `export *`, `export * as ns`, default and namespace
    /// imports, `const` aliases and `tsconfig_path` aliases, along chains of
    /// bases across files. The files read are listed in
    /// [`TransformResult::dependencies`]. A base in a `.d.ts` file or in
    /// `node_modules` is not checked (ngtsc reports nothing for a compiled
    /// one), nor is one oxc can't resolve. A class's own
    /// constructor in a component, a directive with a `selector`, a pipe or
    /// an NgModule is checked either way; a directive without a `selector`
    /// keeps `ɵɵinvalidFactory()` and gets no NG2003, as in ngtsc. Not used
    /// in JIT mode.
    ///
    /// Default: `false`, as in ngtsc (the Angular CLI turns it on in new
    /// projects' `tsconfig.json`).
    pub strict_injection_parameters: bool,

    /// Angular's `strictStandalone` compiler option: report NG2023 for a
    /// component, directive or pipe with `standalone: false`. Not used in JIT
    /// mode.
    ///
    /// Default: `false`, as in ngtsc.
    pub strict_standalone: bool,

    /// Angular's `strictTemplates` compiler option. It only tells whether
    /// ngtsc looks for a use of a `deferredImports` class outside of `@defer`
    /// (NG8012, NG8013) in an `<ng-template>` and in the blocks of the control
    /// flow. `None` is the default of the Angular version: `true` since v22.
    pub strict_templates: Option<bool>,

    /// Angular's `fullTemplateTypeCheck` compiler option, which v22 removed:
    /// before, without `strict_templates`, it does the same for these errors.
    pub full_template_type_check: bool,

    /// TypeScript's `declaration` compiler option: whether the `.d.ts` of the
    /// file is written, with [`TransformResult::dts_declarations`]. In full
    /// mode, the typings of a package are only read for them with this option:
    /// the type of an input's transform function that the package has. Partial
    /// mode always reads them.
    ///
    /// Default: `false`.
    pub declaration: bool,

    /// Angular's `compileNonExportedClasses` compiler option: when `false`, a
    /// class the file doesn't export keeps its decorators and isn't compiled,
    /// unless it is a standalone component, directive or pipe. Not used in JIT
    /// mode.
    ///
    /// Default: `true`, as in ngtsc.
    pub compile_non_exported_classes: bool,

    /// TypeScript's `importHelpers` compiler option: the helpers of lowered
    /// decorators (`__decorate`, `__param`, `__metadata`) are imported from
    /// `tslib` when `true`, else declared in the file. For the classes of JIT
    /// mode, and those with `jit: true`.
    ///
    /// Default: `None`, the value in the tsconfig (`tsconfig_path`) where
    /// `cross_file_elision` or `resolve_imported_values` reads other files,
    /// else `false`, as in TypeScript.
    pub import_helpers: Option<bool>,

    /// TypeScript's `useDefineForClassFields` compiler option. For JIT mode,
    /// whose output is JavaScript: when `false`, a field's initializer runs in
    /// the constructor, after the parameter properties are assigned, and a
    /// field without one is dropped, as `tsc` does. Else fields stay class
    /// fields, whose initializers can't read a parameter property. AOT output
    /// is TypeScript: the transform that strips the types lowers its fields. For
    /// it, a derived class with fields gets the constructor `tsc` writes, by
    /// which Angular knows that the dependencies are those of the base class.
    /// With `emitDecoratorMetadata`, a class that is only for another package's
    /// decorator gets none: it would have a `design:paramtypes` of its own.
    ///
    /// Default: `None`, the value in the tsconfig (`tsconfig_path`) where
    /// `cross_file_elision` or `resolve_imported_values` reads other files
    /// (without it there, whether its `target` is ES2022 or newer), else
    /// `true`.
    pub use_define_for_class_fields: Option<bool>,

    /// TypeScript's `experimentalDecorators` compiler option. When `false`, the
    /// decorators of other packages are those of JavaScript, which take other
    /// arguments than `__decorate` passes. As in ngtsc, TypeScript has to lower
    /// them: a file of JIT mode with such a decorator is TypeScript, not
    /// JavaScript, and it and a class with `jit: true` keep the decorators,
    /// except those of Angular on members and constructor parameters.
    ///
    /// Default: `None`, the value in the tsconfig (`tsconfig_path`) where
    /// `cross_file_elision` or `resolve_imported_values` reads other files,
    /// else `true`.
    pub experimental_decorators: Option<bool>,
}

/// Input for host metadata when passed via TransformOptions.
/// Uses owned String types for easier NAPI interop.
#[derive(Debug, Clone, Default)]
pub struct HostMetadataInput {
    /// Host property bindings: `{ "[class.active]": "isActive" }`
    pub properties: Vec<(String, String)>,

    /// Host attribute bindings: `{ "role": "button" }`
    pub attributes: Vec<(String, String)>,

    /// Host event listeners: `{ "(click)": "onClick()" }`
    pub listeners: Vec<(String, String)>,

    /// Special attribute for static class binding.
    pub class_attr: Option<String>,

    /// Special attribute for static style binding.
    pub style_attr: Option<String>,
}

impl Default for TransformOptions {
    fn default() -> Self {
        Self {
            sourcemap: false,
            jit: false,
            hmr: false,
            hmr_template_code: true,
            advanced_optimizations: false,
            i18n_use_external_ids: true,    // Angular's JIT default
            angular_version: None,          // None means assume latest (v19+ behavior)
            legacy_optional_chaining: None, // None: derive default from angular_version
            // Metadata overrides default to None (use extracted/default values)
            selector: None,
            standalone: None,
            encapsulation: None,
            change_detection: None,
            preserve_whitespaces: None,
            host: None,
            // Cross-file elision options (feature-gated)
            #[cfg(feature = "cross_file_elision")]
            cross_file_elision: false,
            #[cfg(feature = "cross_file_elision")]
            resolve_imported_values: false,
            #[cfg(feature = "cross_file_elision")]
            static_dependencies: false,
            #[cfg(feature = "cross_file_elision")]
            base_dir: None,
            #[cfg(feature = "cross_file_elision")]
            tsconfig_path: None,
            #[cfg(feature = "cross_file_elision")]
            file_replacements: None,
            #[cfg(feature = "cross_file_elision")]
            module_cache: None,
            // Resolved imports for host directives
            resolved_imports: None,
            // Class metadata for TestBed support — matches ngc, which always emits
            // it; production bundles strip the guarded call via tree-shaking.
            emit_class_metadata: true,
            lazy_class_references: false,
            minify_component_styles: false,
            component_style_targets: None,
            processed_styles: None,
            compilation_mode: crate::CompilationMode::Full,
            enable_i18n_legacy_message_id_format: false,
            i18n_preserve_whitespace_for_legacy_extraction: true,
            i18n_normalize_line_endings_in_icus: false,
            external_runtime_styles: false,
            only_explicit_defer_dependency_imports: false,
            forbid_orphan_components: false,
            enable_template_source_locations: false,
            root_dirs: None,
            use_case_sensitive_file_names: true,
            strict_injection_parameters: false,
            strict_standalone: false,
            strict_templates: None,
            full_template_type_check: false,
            declaration: false,
            compile_non_exported_classes: true,
            import_helpers: None,
            use_define_for_class_fields: None,
            experimental_decorators: None,
        }
    }
}

impl TransformOptions {
    /// Whether the definitions of components list their dependencies, see
    /// `static_dependencies`.
    fn resolves_scopes(&self) -> bool {
        #[cfg(feature = "cross_file_elision")]
        let is_on = self.static_dependencies && self.resolve_imported_values;
        #[cfg(not(feature = "cross_file_elision"))]
        let is_on = false;
        is_on && !self.compilation_mode.is_partial() && !self.jit && !self.hmr
    }

    /// Whether the target compiler has [`AngularVersion::reads_signals_flag`];
    /// the newest one doesn't.
    fn reads_signals_flag(&self) -> bool {
        self.angular_version.is_some_and(|v| v.reads_signals_flag())
    }

    /// See [`AngularVersion::supports_control_feature`].
    fn supports_control_feature(&self) -> bool {
        self.angular_version.is_none_or(|v| v.supports_control_feature())
    }

    /// Whether ngtsc type-checks the content of templates and of control flow
    /// blocks (`getTypeCheckingConfig` in compiler-cli's `compiler.ts`).
    pub(crate) fn checks_template_bodies(&self) -> bool {
        match self.angular_version {
            Some(version) if version.major < 22 => {
                self.strict_templates == Some(true) || self.full_template_type_check
            }
            _ => self.strict_templates != Some(false),
        }
    }

    /// Compute the implicit standalone value based on the Angular version.
    ///
    /// - Returns `true` for Angular v19+ or when version is unknown (None)
    /// - Returns `false` for Angular v18 and earlier
    pub fn implicit_standalone(&self) -> bool {
        self.angular_version.map(|v| v.supports_implicit_standalone()).unwrap_or(true) // Default to true when version is unknown
    }
}

/// Pre-resolved external resources for component transformation.
///
/// The build tool (e.g., Vite) resolves `templateUrl` and `styleUrls` before
/// calling the Rust compiler, since file I/O and preprocessing (SCSS, etc.)
/// needs to happen in JavaScript.
#[derive(Debug, Default)]
pub struct ResolvedResources {
    /// Map from templateUrl path to resolved template content.
    pub templates: HashMap<String, String>,

    /// Map from styleUrl path to resolved (preprocessed) style content.
    pub styles: HashMap<String, Vec<String>>,
}

/// A style written in a component: in `styles`, or in a `<style>` element of its template.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InlineStyle {
    /// The text, as the compiler reads it.
    pub source: String,

    /// The `templateUrl`, as written, of the template with the `<style>` element. `None` for a
    /// style in the component's file.
    pub template_url: Option<String>,
}

/// An [`InlineStyle`] and the CSS to use for it.
#[derive(Debug, Clone, Default)]
pub struct ProcessedStyle {
    /// The style as written.
    pub style: InlineStyle,

    /// The CSS.
    pub css: String,
}

/// Replaces the inline styles in `styles` with what `options.processed_styles` has for them.
/// Returns the ones it does not have, as [`TransformResult::unprocessed_styles`].
fn use_processed_styles<'a>(
    allocator: &'a Allocator,
    styles: &mut [Ident<'a>],
    template_url: Option<&str>,
    options: &TransformOptions,
) -> Vec<InlineStyle> {
    use oxc_allocator::FromIn;

    let Some(processed) = &options.processed_styles else { return Vec::new() };
    let mut unprocessed = Vec::new();
    for style in styles {
        // An empty style is none, whatever its language.
        if style.trim().is_empty() {
            continue;
        }
        let known = processed.iter().find(|known| {
            known.style.source == style.as_str()
                && known.style.template_url.as_deref() == template_url
        });
        if let Some(known) = known {
            *style = Ident::from_in(known.css.as_str(), allocator);
        } else {
            unprocessed.push(InlineStyle {
                source: style.to_string(),
                template_url: template_url.map(str::to_string),
            });
        }
    }
    unprocessed
}

/// Result of transforming an Angular file.
#[derive(Debug, Default)]
pub struct TransformResult {
    /// The transformed code.
    pub code: String,

    /// Source map (if sourcemap option was enabled).
    pub map: Option<String>,

    /// Files this file depends on (for watch mode).
    /// Includes template URLs and style URLs.
    pub dependencies: Vec<String>,

    /// Template updates for HMR.
    /// Maps component ID (path@ClassName, the path relative to the root
    /// directories) to compiled template function, or to an empty string
    /// without [`TransformOptions::hmr_template_code`].
    pub template_updates: IndexMap<String, String>,

    /// Style updates for HMR.
    /// Maps component ID to list of styles.
    pub style_updates: IndexMap<String, Vec<String>>,

    /// For HMR: maps the ID of each compiled component (path@ClassName) to its
    /// `@Component` decorator's callee as written in the source (`Component`,
    /// `Cmp` for `import { Component as Cmp }`, `ng.Component` for a namespace
    /// import).
    ///
    /// Deprecated: kept for existing callers; the bundled Vite plugin no
    /// longer reads it and uses [`Self::hmr_fingerprint`] instead.
    pub component_decorators: IndexMap<String, String>,

    /// For HMR: the fingerprint of the source with the templates and styles of
    /// the compiled components left out (see
    /// [`super::component_hmr_fingerprint`]). A build tool compares it with
    /// the fingerprint of the edited file, taken for the same class names:
    /// when they are equal, only those changed and HMR updates are enough.
    /// `None` unless `hmr` is on.
    pub hmr_fingerprint: Option<String>,

    /// For HMR: whether a component of the file has no HMR code, because the
    /// Angular version can't update it (see [`HmrForm::of_component`]), it is a
    /// partial declaration, or its place in the file has no room for it. A new
    /// template or stylesheet of the file may be for this component, which takes
    /// a reload of the page.
    pub has_component_without_hmr: bool,

    /// The compiled components, in source order. Empty unless `hmr` is on.
    pub hmr_components: Vec<HmrComponent>,

    /// Compilation diagnostics (errors and warnings).
    pub diagnostics: Vec<OxcDiagnostic>,

    /// Stylesheet `<link>`s in compiled templates (`<link rel="stylesheet"
    /// href="...">`) whose `href` was not in the resolved styles, as written.
    ///
    /// ngtsc loads these like `styleUrls`, relative to the component file.
    /// They are only known once the template is parsed, so a build tool
    /// learns them here: it can read them, add them to
    /// [`ResolvedResources::styles`] and transform again. Each entry also has
    /// a COMPONENT_RESOURCE_NOT_FOUND error in `diagnostics` (one per
    /// component that links it), and only resources that were passed are
    /// checked.
    pub missing_link_urls: Vec<String>,

    /// Inline styles [`TransformOptions::processed_styles`] does not have. They are compiled as
    /// written. Empty without that option.
    pub unprocessed_styles: Vec<InlineStyle>,

    /// Number of components found in the file.
    pub component_count: usize,

    /// `.d.ts` type declarations for Angular classes.
    ///
    /// Each entry contains the class name and the static member declarations
    /// that should be injected into the corresponding `.d.ts` class body.
    /// This enables library builds to include proper Ivy type declarations
    /// for template type-checking by consumers.
    ///
    /// The declarations use `i0` as the namespace alias for `@angular/core`.
    /// Consumers must ensure their `.d.ts` files include:
    /// ```typescript
    /// import * as i0 from "@angular/core";
    /// ```
    pub dts_declarations: Vec<crate::dts::DtsDeclaration>,
}

impl TransformResult {
    /// Create a new empty transform result.
    pub fn new() -> Self {
        Self::default()
    }

    /// Check if there are any errors.
    pub fn has_errors(&self) -> bool {
        use oxc_diagnostics::Severity;
        self.diagnostics.iter().any(|d| d.severity == Severity::Error)
    }

    /// Check if there are any warnings.
    pub fn has_warnings(&self) -> bool {
        use oxc_diagnostics::Severity;
        self.diagnostics.iter().any(|d| d.severity == Severity::Warning)
    }
}

/// Result of compiling a template to JavaScript.
#[derive(Debug, Default)]
pub struct TemplateCompileOutput {
    /// The compiled template function as JavaScript code.
    pub code: String,

    /// Source map (if sourcemap option was enabled).
    pub map: Option<oxc_sourcemap::OwnedSourceMap>,
}

impl TemplateCompileOutput {
    /// Create a new template compile output with just code.
    pub fn new(code: String) -> Self {
        Self { code, map: None }
    }

    /// Create a new template compile output with code and source map.
    pub fn with_source_map(code: String, map: Option<oxc_sourcemap::OwnedSourceMap>) -> Self {
        Self { code, map }
    }
}

/// Output from compiling a template for HMR.
/// Includes the template function, constant declarations, extracted styles, and consts array.
#[derive(Debug)]
pub struct HmrTemplateCompileOutput {
    /// The compiled template function as JavaScript code.
    pub template_js: String,

    /// Constant declarations (child view functions, pooled constants) as JavaScript code.
    /// These need to be included in the HMR update module before the component definition.
    pub declarations_js: String,

    /// Styles extracted from `<style>` tags in the template.
    /// These must be included in the HMR update module to avoid constant pool mismatches.
    pub styles: std::vec::Vec<String>,

    /// The `href`s of the template's stylesheet `<link>`s, as written. The
    /// full transform loads them like `styleUrls` (see
    /// [`TransformResult::missing_link_urls`]); an HMR caller reads them the
    /// same way and passes their contents with the component's other styles.
    pub style_urls: std::vec::Vec<String>,

    /// The consts array as JavaScript code.
    /// This must be included in the HMR update module to match the template function's
    /// constant references. Without this, the template may reference indices that don't
    /// exist in the old component definition's consts array.
    pub consts_js: Option<String>,

    /// The number of element, text and container slots the template creates.
    pub decls: u32,

    /// The number of binding slots the template uses.
    pub vars: u32,

    /// The `ngContentSelectors` array as JavaScript code, when the template projects
    /// content. It refers to a constant declared in `declarations_js`.
    pub ng_content_selectors_js: Option<String>,

    /// Whether the template needs `ɵɵAnimationsFeature()`: it uses
    /// `animate.leave` and the version is v20.2.0 to v20.3.0 (see
    /// [`crate::hmr::HmrTemplateFields::animations_feature`]).
    pub animations_feature: bool,

    /// Non-fatal diagnostics the pipeline reported while compiling (warnings,
    /// advice). Error-severity diagnostics are returned as `Err` instead, since
    /// the emitted code cannot be trusted.
    pub diagnostics: Vec<OxcDiagnostic>,
}

/// Compiled component information.
#[derive(Debug)]
pub struct CompiledComponent<'a> {
    /// Component metadata.
    pub metadata: ComponentMetadata<'a>,

    /// Compiled template function.
    pub template_fn: Option<FunctionExpr<'a>>,

    /// Compiled template as JavaScript string.
    pub template_js: Option<String>,
}

/// Map from imported identifier name to its source module path.
///
/// This is used to track where constructor dependency tokens come from,
/// enabling proper namespace aliasing in the compiled output.
///
/// Example:
/// ```typescript
/// import { AuthService } from "@bitwarden/common/auth/abstractions/auth.service";
/// import { ServiceA, ServiceB } from "./services";
/// ```
/// Results in:
/// ```text
/// {
///   "AuthService" -> "@bitwarden/common/auth/abstractions/auth.service",
///   "ServiceA" -> "./services",
///   "ServiceB" -> "./services"
/// }
/// ```
/// Information about an imported symbol.
#[derive(Debug, Clone)]
pub struct ImportInfo<'a> {
    /// The source module path (e.g., "@angular/core", "./services").
    pub source_module: Ident<'a>,
    /// Whether this is a named import that can be reused with bare name.
    /// True for: `import { AuthService } from "module"`
    /// False for: `import * as core from "module"` (namespace imports)
    pub is_named_import: bool,
    /// Whether this is a type-only import (`import type { X }` or `import { type X }`).
    /// Type-only imports are erased at runtime and should not generate namespace
    /// imports for `setClassMetadata()` type references.
    pub is_type_only: bool,
    /// Original exported name on the source module, when it differs from the
    /// local binding name. Used to build correct `import('./mod').then(m => m.X)`
    /// chains for `@defer` dependency resolvers.
    ///
    /// - `import { Foo }` → `None` (export name equals local name)
    /// - `import { Foo as Bar }` → `Some("Foo")` (use original exported name)
    /// - `import Foo from "./mod"` → `Some("default")` (default export)
    /// - `import * as ns from "./mod"` → `None` (namespace, not deferrable)
    pub imported_name: Option<Ident<'a>>,
    /// The export name of `import { "s-dir" as SDir }`: a string that is not
    /// an identifier name (`imported_name` is `None` then). The `.d.ts`
    /// names it `typeof i1["s-dir"]`.
    pub string_export_name: Option<Ident<'a>>,
    /// Whether this binding is a default import (`import Foo from "./mod"`),
    /// as opposed to `import { default as Foo }`, which `imported_name` alone
    /// cannot distinguish. ngtsc's `typeToValue` treats the two differently:
    /// a default import resolves LOCAL (emits `Foo` and pins the import
    /// declaration) while `{ default as Foo }` resolves IMPORTED
    /// (`i1.default`).
    pub is_default_import: bool,
    /// Whether this named or default import is a `const enum` where it is
    /// declared, as far as the cross-file analysis can tell (only with
    /// `resolve_imported_values`). Read only by the class metadata `type:` of
    /// a constructor parameter, which ngtsc writes as `undefined` for one.
    /// DI tokens, `imports:` and `@defer` don't read it.
    pub is_const_enum: bool,
}

/// Map from local identifier name to its import information.
///
/// Used to look up where a constructor dependency token was imported from
/// and whether it can be reused with a bare name or requires namespace prefix.
pub type ImportMap<'a> = FxHashMap<Ident<'a>, ImportInfo<'a>>;

/// Build an import map from the program's import declarations.
///
/// Extracts all imports and maps the local identifier name to the
/// source module path and import type. This enables:
/// - Looking up where a constructor dependency token was imported from
/// - Determining if the import can be reused with bare name (named import)
///   or requires namespace prefix (namespace import)
///
/// # Arguments
///
/// * `allocator` - Memory allocator for creating new Atoms
/// * `program_body` - The program's statement list
/// * `resolved_imports` - Optional map of identifier names to resolved module paths.
///   When provided, these paths override the source module from the import declaration.
///   This is used to resolve barrel exports to actual file paths.
///
/// Handles:
/// - Named imports: `import { AuthService } from "@angular/core"`
///   -> `is_named_import: true` (can use bare `AuthService`)
/// - Named imports with alias: `import { AuthService as Auth } from "@angular/core"`
///   -> `is_named_import: true` (can use bare `Auth`)
/// - Default imports: `import DefaultService from "@bitwarden/common"`
///   -> `is_named_import: true` (can use bare `DefaultService`)
/// - Namespace imports: `import * as core from "@angular/core"`
///   -> `is_named_import: false` (need namespace prefix)
pub fn build_import_map<'a>(
    allocator: &'a Allocator,
    program_body: &[Statement<'a>],
    resolved_imports: Option<&HashMap<String, String>>,
) -> ImportMap<'a> {
    let mut import_map = ImportMap::default();

    for stmt in program_body {
        let Statement::ImportDeclaration(import_decl) = stmt else {
            continue;
        };

        // A source with a lone surrogate (`'\uD800'`) can't be named in a
        // generated import: unless `resolved_imports` names another path, its
        // bindings stay unmapped and are referenced as written (import elision
        // keeps them, see `ImportElisionAnalyzer::analyze`).
        let default_source_module = import_decl.source.value.as_str().map(Ident::from);

        // `import type { ... }` makes all specifiers type-only
        let decl_is_type_only = import_decl.import_kind == ImportOrExportKind::Type;

        // Process all specifiers
        let Some(specifiers) = &import_decl.specifiers else {
            // Side-effect import: `import 'foo'` - no identifiers to map
            continue;
        };

        for specifier in specifiers {
            match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(spec) => {
                    // Named import: `import { AuthService } from "module"`
                    // or aliased: `import { AuthService as Auth } from "module"`
                    // We use the local name as the key
                    // Named imports CAN be reused with bare name
                    let local_name: Ident<'a> = spec.local.name.clone().into();

                    // Type-only if the declaration is `import type { ... }` or the specifier
                    // is `import { type X }` (inline type specifier)
                    let is_type_only =
                        decl_is_type_only || spec.import_kind == ImportOrExportKind::Type;

                    // Check if we have a resolved path for this identifier
                    let Some(source_module) = resolved_imports
                        .and_then(|m| m.get(local_name.as_str()))
                        .map(|resolved| Ident::from(allocator.alloc_str(resolved)))
                        .or(default_source_module)
                    else {
                        continue;
                    };

                    // `import { Foo as Bar }` → export name `Foo` for `i1.Foo` / @defer.
                    // Path rewrite via `resolved_imports` does not change the export
                    // name on the target (still `Foo`); only an extended API could
                    // supply a different target export after a barrel rename.
                    let imported_export_name = module_export_name_to_str(&spec.imported);
                    let imported_name = imported_export_name
                        .filter(|exported| *exported != local_name.as_str())
                        .map(|exported| Ident::from(allocator.alloc_str(exported)));
                    let string_export_name = match &spec.imported {
                        ModuleExportName::StringLiteral(lit) if imported_export_name.is_none() => {
                            lit.value.as_str().map(|name| Ident::from(allocator.alloc_str(name)))
                        }
                        _ => None,
                    };

                    import_map.insert(
                        local_name,
                        ImportInfo {
                            source_module,
                            is_named_import: true,
                            is_type_only,
                            imported_name,
                            string_export_name,
                            is_default_import: false,
                            is_const_enum: false,
                        },
                    );
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(spec) => {
                    // Default import: `import DefaultService from "module"`
                    // Default imports CAN be reused with bare name
                    let local_name: Ident<'a> = spec.local.name.clone().into();

                    // Check if we have a resolved path for this identifier
                    let Some(source_module) = resolved_imports
                        .and_then(|m| m.get(local_name.as_str()))
                        .map(|resolved| Ident::from(allocator.alloc_str(resolved)))
                        .or(default_source_module)
                    else {
                        continue;
                    };

                    import_map.insert(
                        local_name,
                        ImportInfo {
                            source_module,
                            is_named_import: true,
                            is_type_only: decl_is_type_only,
                            // Default imports always resolve to `m.default` in
                            // dynamic-import chains, regardless of the local
                            // binding name.
                            imported_name: Some(Ident::from("default")),
                            string_export_name: None,
                            is_default_import: true,
                            is_const_enum: false,
                        },
                    );
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(spec) => {
                    // Namespace import: `import * as core from "module"`
                    // Namespace imports CANNOT be reused with bare name for individual symbols
                    let local_name: Ident<'a> = spec.local.name.clone().into();

                    // Check if we have a resolved path for this identifier
                    let Some(source_module) = resolved_imports
                        .and_then(|m| m.get(local_name.as_str()))
                        .map(|resolved| Ident::from(allocator.alloc_str(resolved)))
                        .or(default_source_module)
                    else {
                        continue;
                    };

                    import_map.insert(
                        local_name,
                        ImportInfo {
                            source_module,
                            is_named_import: false,
                            is_type_only: decl_is_type_only,
                            imported_name: None,
                            string_export_name: None,
                            is_default_import: false,
                            is_const_enum: false,
                        },
                    );
                }
            }
        }
    }

    import_map
}

/// Extract a `ModuleExportName` as a plain string slice when it's an
/// identifier name, also one written as a string (`import { "Foo" as F }`
/// reads `i1.Foo`, as in ngtsc). Other strings (`import { "string-name" as
/// foo }`) can't be read as `i1.name` and return `None`.
fn module_export_name_to_str<'a>(name: &ModuleExportName<'a>) -> Option<&'a str> {
    match name {
        ModuleExportName::IdentifierName(id) => Some(id.name.as_str()),
        ModuleExportName::IdentifierReference(id) => Some(id.name.as_str()),
        ModuleExportName::StringLiteral(lit) => {
            lit.value.as_str().filter(|name| oxc_syntax::identifier::is_identifier_name(name))
        }
    }
}

/// Find the byte position (in the source) just after the last import statement.
///
/// Resolve namespace imports for factory dependency tokens.
///
/// The import elision phase removes type-only imports (e.g., `import { Store } from '@ngrx/store'`)
/// because constructor parameter types are considered type-only. However, the factory function
/// needs to reference these types at runtime (e.g., `i0.ɵɵinject(Store)`).
///
/// This function replaces bare `ReadVar` tokens with namespace-prefixed `ReadProp` references
/// (e.g., `Store` → `i1.Store`) for any token that has a corresponding import in the import map.
/// A member chain is resolved through its leftmost name, like ngtsc's `typeToValue`: a
/// qualified type `ns.one.One` reads off the namespace import (`i1.one.One`), and
/// `mod.Foo` off the named import (`i1.mod.Foo`).
/// This ensures the factory works correctly even after import elision.
///
/// Only type-annotation tokens are rewritten. Like ngtsc's `getConstructorDependencies`
/// (`annotations/common/src/di.ts`), an `@Inject(TOKEN)` or `@Attribute(NAME)` token is
/// the expression as written, and a default import (`import Foo from './foo'`) stays `Foo`
/// (`typeToValue`'s LOCAL reference with a `defaultImportStatement`), as does a type
/// written through its own import (`StringConsts::reuses_import`). Import elision keeps
/// these imports.
///
/// A type that names no value gives no token, so the dep is invalid.
fn resolve_factory_dep_namespaces<'a>(
    allocator: &'a Allocator,
    deps: &mut oxc_allocator::Vec<'a, crate::factory::R3DependencyMetadata<'a>>,
    class: &oxc_ast::ast::Class<'a>,
    string_consts: &crate::directive::StringConsts<'a>,
    import_map: &ImportMap<'a>,
    namespace_registry: &mut NamespaceRegistry<'a>,
) {
    // One dep per constructor parameter, in order, the rest parameter last.
    let params: std::vec::Vec<_> = crate::util::find_constructor(class)
        .map(|ctor| crate::util::ctor_params(&ctor.value.params).collect())
        .unwrap_or_default();
    let type_params = crate::class_metadata::type_param_names_of(class);
    for (index, dep) in deps.iter_mut().enumerate() {
        let Some(token) = dep.token.as_mut() else { continue };
        let from_decorator = params.get(index).is_some_and(|param| {
            crate::factory::ParamDecorators::read(param.decorators, Some(string_consts))
                .token
                .is_some()
        });
        let is_member_chain = matches!(token, OutputExpression::ReadProp(_));
        let path = member_chain_path(token);
        // Only a name, or a member chain on one, can be an import.
        let OutputExpression::ReadVar(var) = member_chain_root(token) else { continue };
        let name = var.name;
        let import_info = import_map.get(&name);
        // A type names no value when it is a class type parameter (even one named like an
        // import), an interface, a type alias or a `const enum` (#653).
        let names_no_value = !from_decorator
            && (!is_member_chain && type_params.contains(&name)
                || path.as_ref().is_some_and(|path| {
                    string_consts.type_names_no_value(path, class, import_info.is_some())
                }));
        // Type-only imports (`import type { X }` / `import { type X }`) are erased at runtime,
        // so they cannot be used as DI tokens either (#288). Flag the dep so the factory
        // collapses to `ɵɵinvalidFactory()` and avoid registering a namespace that would
        // otherwise add a runtime import for the module.
        if names_no_value || import_info.is_some_and(|info| info.is_type_only) {
            dep.token = None;
            dep.type_only_invalid = true;
            continue;
        }
        let Some(import_info) = import_info else { continue };
        if from_decorator
            || import_info.is_default_import
            || path.is_some_and(|path| string_consts.reuses_import(&path, class))
        {
            continue;
        }
        // Replace with namespace-prefixed reference: i1.Store instead of Store
        let namespace = OutputExpression::ReadVar(oxc_allocator::Box::new_in(
            ReadVarExpr {
                name: namespace_registry.get_or_assign(&import_info.source_module),
                source_span: None,
            },
            &allocator,
        ));
        *member_chain_root(token) = if is_member_chain && !import_info.is_named_import {
            // `ns.X` for `import * as ns`: the emitted namespace import is `ns` itself.
            namespace
        } else {
            OutputExpression::ReadProp(oxc_allocator::Box::new_in(
                ReadPropExpr {
                    receiver: oxc_allocator::Box::new_in(namespace, &allocator),
                    // Export name when aliased (`Foo as Bar` → `i1.Foo`).
                    name: import_info.imported_name.unwrap_or(name),
                    optional: false,
                    source_span: None,
                },
                &allocator,
            ))
        };
    }
}

/// The names of a member chain, from its root: `ns.one.One` → `[ns, one, One]`.
fn member_chain_path<'a>(expr: &OutputExpression<'a>) -> Option<std::vec::Vec<Ident<'a>>> {
    match expr {
        OutputExpression::ReadVar(var) => Some(vec![var.name]),
        OutputExpression::ReadProp(prop) => {
            let mut path = member_chain_path(&prop.receiver)?;
            path.push(prop.name);
            Some(path)
        }
        _ => None,
    }
}

/// The leftmost expression of a property-read chain: `ns` in `ns.one.One`.
fn member_chain_root<'b, 'a>(expr: &'b mut OutputExpression<'a>) -> &'b mut OutputExpression<'a> {
    match expr {
        OutputExpression::ReadProp(prop) => member_chain_root(&mut prop.receiver),
        other => other,
    }
}

/// The `.d.ts` type reference of the class named `local` in this file,
/// like ngtsc's `toR3Reference` (annotations/common/src/util.ts), which
/// emits it with `ImportFlags.ForceNewImport | AllowTypeImports`:
/// `LocalIdentifierStrategy` (imports/src/emitter.ts) keeps the name of a
/// class this file declares, and any other is its export through a
/// namespace import of the `.d.ts` (`i1.Dep`, `i1.default`). A name that
/// isn't imported stays as written.
///
/// An export named by a string that isn't an identifier name gives
/// `i1["s-dir"]`, so the type is `typeof i1["s-dir"]` (TS reads
/// `(typeof i1)["s-dir"]`); ngtsc writes `typeof i1.s-dir`, which does not
/// parse.
fn dts_type_ref<'a>(
    local: &str,
    import_map: &ImportMap<'a>,
    registry: &mut NamespaceRegistry<'a>,
) -> String {
    match import_map.get(&Ident::from(local)) {
        Some(info) if info.is_named_import => {
            let export = info
                .string_export_name
                .as_ref()
                .or(info.imported_name.as_ref())
                .map_or(local, |name| name.as_str());
            dts_export_ref(&info.source_module, export, registry)
        }
        _ => local.to_string(),
    }
}

/// The `.d.ts` type reference of the export `export` of `module`: `i1.Dep`,
/// or `i1["s-dir"]` for an export name that isn't an identifier name.
fn dts_export_ref<'a>(
    module: &Ident<'a>,
    export: &str,
    registry: &mut NamespaceRegistry<'a>,
) -> String {
    dts::export_member(registry.get_or_assign(module).as_str(), export)
}

/// Where a host directive comes from, when it's imported: the module, the
/// export's name, and the members read off the export. `ns.X` (`import * as
/// ns`) is the export `X`; `obj.X` is the member `X` of the export `obj`. The
/// names are the module's: `Foo` for `import { Foo as Bar }`, `default` for a
/// default import.
fn host_directive_source<'a>(
    expr: &OutputExpression<'a>,
    import_map: &ImportMap<'a>,
) -> Option<(Ident<'a>, Ident<'a>, std::vec::Vec<Ident<'a>>)> {
    let mut members = std::vec::Vec::new();
    let mut expr = expr;
    let (module, export) = loop {
        expr = match expr {
            OutputExpression::ReadProp(prop) => {
                members.push(prop.name);
                &*prop.receiver
            }
            OutputExpression::ReadKey(key) => {
                let OutputExpression::Literal(literal) = &*key.index else { return None };
                let LiteralValue::String(name) = &literal.value else { return None };
                members.push(*name);
                &*key.receiver
            }
            OutputExpression::External(external) => {
                break (external.value.module_name?, external.value.name?);
            }
            OutputExpression::ReadVar(var) => {
                let info = import_map.get(&var.name)?;
                let member = if info.is_named_import { None } else { members.pop() };
                let export = member.unwrap_or_else(|| {
                    info.string_export_name.or(info.imported_name).unwrap_or(var.name)
                });
                break (info.source_module, export);
            }
            _ => return None,
        };
    };
    members.reverse();
    Some((module, export, members))
}

/// The `.d.ts` type of a host directive that [`host_directive_source`] found.
fn dts_host_directive_ref<'a>(
    module: &Ident<'a>,
    export: &str,
    members: &[Ident<'a>],
    registry: &mut NamespaceRegistry<'a>,
) -> String {
    members.iter().fold(dts_export_ref(module, export, registry), |object, member| {
        dts::export_member(&object, member)
    })
}

/// `i1.name` for the export `name` of `specifier` in the `.d.ts`, or
/// `i1["h-dir"]` for an export named by a string.
fn dts_module_ref<'a>(
    allocator: &'a Allocator,
    specifier: &str,
    name: &str,
    registry: &mut NamespaceRegistry<'a>,
) -> String {
    dts_export_ref(&Ident::from(allocator.alloc_str(specifier)), name, registry)
}

/// Resolves namespace imports for host directive references in `R3HostDirectiveMetadata`.
///
/// Reads each imported host directive off a namespace import of its module,
/// like ngtsc's `toR3Reference`: `i1.Foo` for `import { Foo as Bar }` and for
/// `ns.Foo` (`import * as ns`), `i1.default` for a default import,
/// `i1["s-dir"]` for a string export name. This ensures the compiled output
/// works correctly even after import elision. Since 22.3.2, one the file has a
/// name for is written by it ([`crate::directive::NameInFile`]).
fn resolve_host_directive_namespaces<'a>(
    allocator: &'a Allocator,
    host_directives: &mut oxc_allocator::Vec<'a, crate::R3HostDirectiveMetadata<'a>>,
    import_map: &ImportMap<'a>,
    namespace_registry: &mut NamespaceRegistry<'a>,
) {
    for hd in host_directives.iter_mut() {
        if let Some(name) = hd.name_in_file {
            hd.directive = name.to_expression(allocator);
            continue;
        }
        let Some((module, export, members)) = host_directive_source(&hd.directive, import_map)
        else {
            continue;
        };
        let namespace = namespace_registry.get_or_assign(&module);
        hd.directive = std::iter::once(export)
            .chain(members)
            .fold(OutputAstBuilder::variable(allocator, namespace), |object, member| {
                OutputAstBuilder::export_read(allocator, object, member)
            });
    }
}

/// This is used to determine where to insert namespace imports so they appear
/// AFTER existing imports but BEFORE other code (like class declarations).
///
/// Returns `Some(position)` if imports were found, or `None` if no imports exist.
fn find_last_import_end(program_body: &[Statement<'_>]) -> Option<usize> {
    let mut last_import_end: Option<u32> = None;

    for stmt in program_body {
        // Check for import declarations and import equals declarations
        // These are the import statement types that Angular's TypeScript transform considers
        // See: packages/compiler-cli/src/ngtsc/translator/src/import_manager/import_typescript_transform.ts
        let span_end = match stmt {
            Statement::ImportDeclaration(import_decl) => Some(import_decl.span.end),
            // Note: TypeScript import equals (import x = require()) are not common in Angular
            // but we handle them for completeness
            _ => None,
        };

        if let Some(end) = span_end {
            last_import_end = Some(last_import_end.map_or(end, |prev| prev.max(end)));
        }
    }

    last_import_end.map(|pos| pos as usize)
}

/// Where the code goes that is added below the imports of a file.
struct AfterImports {
    position: u32,
    /// Whether the code would be on the line of the last import, which has no
    /// `;`, or in the comment behind it.
    needs_line_break: bool,
}

impl AfterImports {
    /// Below the line of the last import, which ends at `import_end`: the
    /// comments behind an import stay with it, as TypeScript prints them.
    /// The position is in none of the `import_edits`, which can remove the
    /// line breaks after an import too.
    #[expect(clippy::cast_possible_truncation, reason = "a source is under 4 GiB")]
    fn new(source: &str, import_end: Option<usize>, import_edits: &[Edit]) -> Self {
        let Some(import_end) = import_end else {
            return Self { position: 0, needs_line_break: false };
        };
        let past_blank = |at: usize| {
            let rest = &source[at..];
            at + rest.len() - rest.trim_start_matches([' ', '\t']).len()
        };
        let first = past_blank(import_end);
        let mut position = first;
        let needs_line_break = loop {
            let rest = &source[position..];
            let mut chars = rest.chars();
            if rest.is_empty() {
                break position > first || !source[..import_end].ends_with(';');
            } else if let Some(ch @ ('\n' | '\r' | '\u{2028}' | '\u{2029}')) = chars.next() {
                let is_pair = ch == '\r' && chars.next() == Some('\n');
                position += ch.len_utf8() + usize::from(is_pair);
                break false;
            } else if rest.starts_with("//") {
                position += rest.find(['\n', '\r', '\u{2028}', '\u{2029}']).unwrap_or(rest.len());
            } else if let Some(comment) = rest.strip_prefix("/*") {
                position += comment.find("*/").map_or(rest.len(), |end| end + 4);
                position = past_blank(position);
            } else {
                // Another statement on the line: a comment ahead of it is its own.
                position = first;
                break !source[..import_end].ends_with(';');
            }
        };
        let mut position = position as u32;
        // The edits are in ascending order, and none is in another.
        for edit in import_edits {
            if edit.start < position && edit.end > position {
                position = edit.end;
            }
        }
        Self { position, needs_line_break }
    }

    /// The edit that writes `code` there.
    fn insert(&self, code: String) -> Edit {
        let needs_line_break = self.needs_line_break && !code.is_empty();
        Edit::insert(self.position, if needs_line_break { format!("\n{code}") } else { code })
    }
}

/// Emits code of a class that has nothing from a template.
struct ClassEmitter(JsEmitter);

impl ClassEmitter {
    fn expression(&self, expr: &OutputExpression<'_>) -> EmittedCode {
        emit_class_expression(&self.0, expr)
    }

    fn statement(&self, stmt: &OutputStatement<'_>) -> EmittedCode {
        let mut code = self.0.emit_statement_code(stmt);
        code.resolve_positions(|_| None);
        code
    }
}

/// Emits an expression that has nothing from a template.
fn emit_class_expression(emitter: &JsEmitter, expr: &OutputExpression<'_>) -> EmittedCode {
    let mut code = emitter.emit_expression_code(expr);
    code.resolve_positions(|_| None);
    code
}

/// Where the classes of a file are declared.
fn class_names(scoping: &oxc_semantic::Scoping) -> ClassNames {
    scoping
        .symbol_ids()
        .filter(|&symbol| scoping.symbol_flags(symbol).is_class())
        .map(|symbol| {
            let name = scoping.symbol_name(symbol).to_string();
            (name, file_span(scoping.symbol_span(symbol)))
        })
        .collect()
}

/// The static fields of a class: `static {name} = {value};` lines.
fn static_fields<const N: usize>(fields: [(&str, EmittedCode); N]) -> EmittedCode {
    let mut code = EmittedCode::default();
    for (name, value) in &fields {
        code.push_static_field(name, value);
    }
    code
}

/// Build the `ɵsetClassMetadata(...)` declaration string for a non-`@Component`
/// decorated class (`@Directive`/`@Pipe`/`@Injectable`/`@NgModule`/`@Service`).
///
/// Mirrors the `@Component` metadata block (without template/style inlining):
/// emits the decorator metadata, `ctorParameters` (reflected from the class, with
/// imported token types namespace-prefixed via the import map), and prop decorators
/// (real `@Input`/`@Output`/query plus synthesized initializer-API). Returns no
/// code when metadata emission is disabled. Matches ngc, which emits
/// `setClassMetadata` for all decorated classes (needed for TestBed overrides).
///
/// The decorators array lists ALL of the class's `@angular/core` decorators in
/// source order — ngtsc's `extractClassMetadata` filters on `isAngularDecorator`
/// (imported from `@angular/core`), so a duplicate `@Directive` or a co-located
/// `@Injectable` appears alongside the decorator that was compiled (issue #521).
#[allow(clippy::too_many_arguments)]
fn build_set_class_metadata_decls<'a>(
    allocator: &'a Allocator,
    class: &'a oxc_ast::ast::Class<'a>,
    class_name: &str,
    options: &TransformOptions,
    source: &'a str,
    string_consts: &crate::directive::StringConsts<'a>,
    import_map: &ImportMap<'a>,
    namespace_registry: &mut NamespaceRegistry<'a>,
    emitter: &ClassEmitter,
) -> EmittedCode {
    if !options.emit_class_metadata || options.advanced_optimizations {
        return EmittedCode::default();
    }

    let angular_decorators: std::vec::Vec<_> = class
        .decorators
        .iter()
        .filter(|d| crate::directive::is_angular_core_decorator(d, Some(string_consts)))
        .collect();
    if angular_decorators.is_empty() {
        return EmittedCode::default();
    }

    let type_expr = OutputExpression::ReadVar(oxc_allocator::Box::new_in(
        ReadVarExpr { name: Ident::from(class_name), source_span: None },
        &allocator,
    ));
    let mut class_metadata = R3ClassMetadata {
        r#type: type_expr,
        decorators: build_decorator_metadata_array(
            &allocator,
            &angular_decorators,
            Some(source),
            None,
            None,
            None,
            Some(string_consts),
        ),
        ctor_parameters: build_ctor_params_metadata_in(
            &allocator,
            class,
            None,
            namespace_registry,
            import_map,
            Some(source),
            Some(string_consts),
        ),
        prop_decorators: build_prop_decorators_metadata_in(
            &allocator,
            class,
            Some(source),
            namespace_registry,
            Some(string_consts),
        ),
    };
    if options.lazy_class_references && !options.compilation_mode.is_partial() {
        class_metadata.read_args_later();
    }
    let core_namespace = namespace_registry.angular_core_ns().as_str();
    let metadata_expr = match options.compilation_mode {
        crate::CompilationMode::Full => {
            compile_class_metadata(allocator, core_namespace, &class_metadata)
        }
        crate::CompilationMode::Partial => crate::partial::compile_declare_class_metadata(
            allocator,
            core_namespace,
            allocator.alloc_str(&crate::partial::declaration_version(options.angular_version)),
            &class_metadata,
        ),
    };
    let mut code = emitter.expression(&metadata_expr);
    code.push_str(";");
    code
}

// ============================================================================
// JIT Compilation Transform
// ============================================================================

/// Identifies which Angular decorator type a class has.
#[derive(Debug, Clone, Copy)]
enum AngularDecoratorKind {
    Component,
    Directive,
    Pipe,
    Injectable,
    Service,
    NgModule,
}

/// Information about an Angular-decorated class for JIT transformation.
struct JitClassInfo {
    /// The class name.
    class_name: String,
    /// Spans of ALL class-level decorators (including @) to be removed.
    all_class_decorator_spans: std::vec::Vec<Span>,
    /// Start of the statement (includes export keyword if present).
    stmt_start: u32,
    /// Start of the class keyword.
    class_start: u32,
    /// End of the class body (the closing `}`).
    class_body_end: u32,
    /// Whether the class is exported (not default).
    is_exported: bool,
    /// Whether the class is export default.
    is_default_export: bool,
    /// Constructor parameter info for ctorParameters; `None` when the class
    /// has no constructor implementation.
    ctor_params: Option<std::vec::Vec<JitCtorParam>>,
    /// Member decorator info for propDecorators (Angular decorators like @Input, @Output).
    member_decorators: std::vec::Vec<JitMemberDecorator>,
    /// All class-level decorator expression texts for __decorate call, in source order.
    all_class_decorator_texts: std::vec::Vec<String>,
    /// Constructor parameter decorators that aren't Angular's, as
    /// `(index, decorator)` pairs that become `__param(index, decorator)` in
    /// the class's __decorate call, after the class decorators (TypeScript's
    /// order).
    param_decorator_texts: std::vec::Vec<(usize, String)>,
    /// The decorators of constructor parameters and of lowered members that ngtsc
    /// can't read, and drops.
    dropped_decorators: std::vec::Vec<Span>,
    /// What `emitDecoratorMetadata` adds to the class decorators.
    metadata: std::vec::Vec<MetadataCall>,
    /// Non-Angular member decorators that need __decorate() calls.
    non_angular_member_decorators: std::vec::Vec<JitNonAngularMemberDecorator>,
    /// Whether the class becomes `let X = class X {}` with an `X = __decorate(...)`:
    /// it has class or parameter decorators left to apply, or it has no name and
    /// a member `__decorate` needs one. Always true for an Angular-decorated class.
    restructure: bool,
    /// The innermost namespace the class is exported from, which gets an
    /// `NS.X = X` after the `let X = class X` (TypeScript's namespace emit).
    namespace: Option<String>,
    /// Whether a class decorator is Angular's, which lists the constructor.
    has_angular_decorator: bool,
    /// Whether `input()`, `output()`, ... initializers get their decorators.
    synthesize_signal_apis: bool,
    /// Whether any initializer got one: ngtsc's initializer API transform
    /// then doesn't look at the classes inside this one.
    synthesized_signal_apis: bool,
    /// The initializer API calls ngtsc's transform throws for.
    initializer_api_errors: std::vec::Vec<OxcDiagnostic>,
    /// The temporaries of the [`JitMemberKey::Temp`] keys, in source order.
    key_temps: std::vec::Vec<String>,
    /// How the class body names the class, if not by its own name.
    self_alias: Option<JitSelfAlias>,
    /// Whether TypeScript lowers the class: it has decorators of JavaScript
    /// (see [`TransformOptions::experimental_decorators`]).
    native_decorators: bool,
}

impl JitClassInfo {
    /// Whether it needs `__param`.
    fn has_param_decorators(&self) -> bool {
        !self.param_decorator_texts.is_empty()
            || self
                .non_angular_member_decorators
                .iter()
                .any(|m| !m.param_decorator_texts.is_empty())
    }

    /// Where the decorators are that `ctorParameters` and `propDecorators` replace,
    /// or that are dropped.
    fn replaced_decorators(&self) -> impl Iterator<Item = &Span> {
        let params = self.ctor_params.iter().flatten().flat_map(|param| &param.spans);
        params
            .chain(&self.dropped_decorators)
            .chain(self.member_decorators.iter().flat_map(|member| &member.spans))
    }

    /// Whether it needs `__metadata`.
    fn has_metadata(&self) -> bool {
        !self.metadata.is_empty()
            || self.non_angular_member_decorators.iter().any(|m| !m.metadata.is_empty())
    }
}

/// The variable a decorated class reads itself through (`A_1`), as in
/// TypeScript's emit: inside `class A {}`, `A` is the undecorated class, and a
/// class decorator may return another one.
struct JitSelfAlias {
    name: String,
    /// The reads of the class in its body.
    reads: std::vec::Vec<Span>,
}

impl JitSelfAlias {
    /// The alias for `class`, when it has a decorator that isn't Angular's and
    /// reads itself. Angular's return the class they get, so without another
    /// one `A` is the same class everywhere.
    fn new<'s>(
        class: &oxc_ast::ast::Class<'_>,
        program: &Program<'_>,
        scoping: impl FnOnce() -> &'s oxc_semantic::Scoping,
        string_consts: &crate::directive::StringConsts<'_>,
        names: &mut JitKeyTemps,
    ) -> Option<Self> {
        /// Finds the reads outside of decorators, which move out of the class.
        /// TypeScript leaves the shorthand in `{ A }` alone too.
        struct SelfReads<'s> {
            scoping: &'s oxc_semantic::Scoping,
            class: oxc_syntax::symbol::SymbolId,
            spans: std::vec::Vec<Span>,
        }
        impl<'a> oxc_ast_visit::Visit<'a> for SelfReads<'_> {
            fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
                let is_self = it.reference_id.get().is_some_and(|id| {
                    let reference = self.scoping.get_reference(id);
                    reference.is_value() && reference.symbol_id() == Some(self.class)
                });
                if is_self {
                    self.spans.push(it.span);
                }
            }
            fn visit_decorator(&mut self, _: &oxc_ast::ast::Decorator<'a>) {}
            fn visit_object_property(&mut self, it: &oxc_ast::ast::ObjectProperty<'a>) {
                if !it.shorthand {
                    oxc_ast_visit::walk::walk_object_property(self, it);
                }
            }
        }

        if class.decorators.iter().all(|decorator| {
            crate::directive::is_angular_core_decorator(decorator, Some(string_consts))
        }) {
            return None;
        }
        let id = class.id.as_ref()?;
        // It gives the class its symbol.
        let scoping = scoping();
        let mut reads =
            SelfReads { scoping, class: id.symbol_id.get()?, spans: std::vec::Vec::new() };
        oxc_ast_visit::Visit::visit_class_body(&mut reads, &class.body);
        (!reads.spans.is_empty())
            .then(|| Self { name: names.next_alias(&id.name, program), reads: reads.spans })
    }
}

/// What reading a class's decorators needs besides the class itself.
#[derive(Clone, Copy, Default)]
struct JitDecoratorScope<'s> {
    /// The file's bindings, to tell a decorator or initializer API that a
    /// local declaration shadows from the import: ngtsc resolves them through
    /// the type checker. `None` for a top-level class, where the file's imports
    /// and top-level declarations tell.
    bindings: Option<&'s dyn FileBindings>,
    /// The edits of the classes lowered inside the class's member and
    /// constructor parameter decorators. They go with the decorator text the
    /// class moves.
    nested: &'s [Edit],
    angular_version: Option<AngularVersion>,
    /// With `emitDecoratorMetadata`.
    metadata: Option<&'s dyn TypeMetadata>,
}

/// The bindings of a file. Few files need them in JIT mode, so the first use
/// makes them.
trait FileBindings {
    fn scoping(&self) -> &oxc_semantic::Scoping;
}

struct LazyBindings<'p, 'a> {
    program: &'p Program<'a>,
    source: &'p str,
    semantic: std::cell::OnceCell<oxc_semantic::Semantic<'p>>,
}

impl FileBindings for LazyBindings<'_, '_> {
    fn scoping(&self) -> &oxc_semantic::Scoping {
        let build = || {
            oxc_semantic::SemanticBuilder::new()
                // For the type of an enum (see `decorator_metadata`).
                .with_enum_eval(self.source.contains("enum"))
                .build(self.program)
                .semantic
        };
        self.semantic.get_or_init(build).scoping()
    }
}

impl FileBindings for oxc_semantic::Semantic<'_> {
    fn scoping(&self) -> &oxc_semantic::Scoping {
        self.scoping()
    }
}

/// The arguments of a `__metadata` call: a key and a type.
pub(super) type MetadataCall = (&'static str, String);

/// What `emitDecoratorMetadata` adds to the decorators TypeScript lowers. It
/// takes the types of other files (see `decorator_metadata`).
pub(super) trait TypeMetadata {
    /// What it adds to the decorators of `class`.
    fn of_class(&self, class: &oxc_ast::ast::Class<'_>) -> std::vec::Vec<MetadataCall>;

    /// What it adds to the decorators of `element`, a member of `class`.
    fn of_member(
        &self,
        class: &oxc_ast::ast::Class<'_>,
        element: &oxc_ast::ast::ClassElement<'_>,
    ) -> std::vec::Vec<MetadataCall>;
}

impl JitDecoratorScope<'_> {
    /// Whether `expr`'s leading name (`Input` in `Input()`, `ng` in
    /// `ng.Input()`) is bound by a local declaration, not by an import.
    fn binds_locally(&self, expr: &Expression<'_>) -> bool {
        let Some(bindings) = self.bindings else { return false };
        let mut expr = expr;
        let id = loop {
            match expr {
                Expression::CallExpression(call) => expr = &call.callee,
                Expression::StaticMemberExpression(member) => expr = &member.object,
                Expression::Identifier(id) => break id,
                _ => return false,
            }
        };
        let scoping = bindings.scoping();
        id.reference_id
            .get()
            .and_then(|reference| scoping.get_reference(reference).symbol_id())
            .is_some_and(|symbol| !scoping.symbol_flags(symbol).is_import())
    }

    /// Whether `expr` reads a binding of a scope around the class other than
    /// the file's (`URL` in `function f() { const URL = ''; @Component({
    /// templateUrl: URL }) class C {} }`). The resource folding reads names
    /// from the file's top-level declarations only, so it would read a
    /// same-named one there instead. Bindings declared inside `expr` itself
    /// are left to the evaluator.
    fn reads_enclosing_binding(&self, expr: &Expression<'_>) -> bool {
        struct Reads<'s> {
            scoping: &'s oxc_semantic::Scoping,
            span: Span,
            found: bool,
        }
        impl<'a> oxc_ast_visit::Visit<'a> for Reads<'_> {
            fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
                // A type position (`URL as S`) reads no value.
                let Some(symbol) = it
                    .reference_id
                    .get()
                    .map(|reference| self.scoping.get_reference(reference))
                    .filter(|reference| reference.is_value())
                    .and_then(|reference| reference.symbol_id())
                else {
                    return;
                };
                let declared = self.scoping.symbol_span(symbol);
                if self.scoping.symbol_scope_id(symbol) != self.scoping.root_scope_id()
                    && !(self.span.start <= declared.start && declared.end <= self.span.end)
                {
                    self.found = true;
                }
            }
        }
        let Some(bindings) = self.bindings else { return false };
        let mut reads = Reads { scoping: bindings.scoping(), span: expr.span(), found: false };
        oxc_ast_visit::Visit::visit_expression(&mut reads, expr);
        reads.found
    }

    /// The source text of `span`, with the nested classes' edits inside it.
    fn text(&self, source: &str, span: Span) -> String {
        let edits: std::vec::Vec<Edit> = self
            .nested
            .iter()
            .filter(|edit| span.start <= edit.start && edit.end <= span.end)
            .map(|edit| Edit {
                start: edit.start - span.start,
                end: edit.end - span.start,
                ..edit.clone()
            })
            .collect();
        if edits.is_empty() {
            return signal_debug_name::source_text(source, span).into_owned();
        }
        apply_edits(&source[span.start as usize..span.end as usize], edits)
    }
}

/// Constructor parameter info for JIT ctorParameters generation.
struct JitCtorParam {
    /// The type name (if resolvable to a runtime value).
    type_name: Option<String>,
    /// Angular decorators on the parameter, as source text spans.
    decorators: std::vec::Vec<JitParamDecorator>,
    /// Where they are in the source.
    spans: std::vec::Vec<Span>,
}

/// A single decorator on a constructor parameter.
struct JitParamDecorator {
    /// The decorator name (e.g., "Optional", "Inject").
    name: String,
    /// The decorator arguments as source text (e.g., "TOKEN" for @Inject(TOKEN)).
    args: Option<String>,
}

/// A member (property/method) with its Angular decorators for propDecorators.
struct JitMemberDecorator {
    /// The property/member name.
    member_name: String,
    /// Whether the member name came from a string-literal key (`'x-y'`) and
    /// must be quoted in the `propDecorators` object literal.
    quoted_key: bool,
    /// The Angular decorators on this member.
    decorators: std::vec::Vec<JitParamDecorator>,
    /// The decorators in the source that these replace.
    spans: std::vec::Vec<Span>,
}

/// A non-Angular member decorator that needs to be lowered via __decorate().
struct JitNonAngularMemberDecorator {
    /// How the `__decorate` call names the member.
    key: JitMemberKey,
    /// Whether the member is static.
    is_static: bool,
    /// Whether this is a property (field) vs a method/accessor.
    /// TypeScript uses `void 0` for properties and `null` for methods/accessors.
    is_property: bool,
    /// The decorator expression texts (e.g., "Selector()", "Action(AddTodo)").
    decorator_texts: std::vec::Vec<String>,
    /// The decorators of a method's parameters, by the parameter's index.
    param_decorator_texts: std::vec::Vec<(usize, String)>,
    /// What `emitDecoratorMetadata` adds to the decorators.
    metadata: std::vec::Vec<MetadataCall>,
}

/// How a member's `__decorate` call names the member, as TypeScript's
/// `getExpressionForPropertyName` (legacy decorators) does.
enum JitMemberKey {
    /// A static name, emitted as a string literal.
    Name(String),
    /// A key emitted as written: a numeric key (`1`, `[1]`), or a computed
    /// key that is another simple literal (`[`a`]`, `[true]`).
    Literal(String),
    /// Any other computed key, which TypeScript evaluates once into a
    /// temporary: the key becomes `[_a = key]` and `__decorate` gets `_a`.
    /// Holds the start of the key expression.
    Temp(u32),
}

/// Whether `local_name` resolves to the named `@angular/core` export.
///
/// Matches when the import is from `@angular/core` AND the original exported
/// name equals `exported_name` — so `import { Injectable as Service }` does
/// not pass `is_angular_core_export(.., "Service", "Service")` even though
/// the local binding is `Service`. Bare `import { Service }` (no alias)
/// passes because `imported_name` is `None`, meaning the local name and the
/// exported name agree.
pub(crate) fn is_angular_core_export(
    import_map: &ImportMap<'_>,
    local_name: &str,
    exported_name: &str,
) -> bool {
    let Some(info) = import_map.get(&Ident::from(local_name)) else { return false };
    if info.source_module.as_str() != CORE {
        return false;
    }
    match &info.imported_name {
        Some(imported) => imported.as_str() == exported_name,
        None => local_name == exported_name,
    }
}

/// Whether `local_name` is a namespace import (`import * as ns from ...`)
/// from `@angular/core`. Used to validate namespace-style decorator calls
/// like `@ns.Service()` — without this check, any third-party namespace
/// `Service` decorator would classify as the Angular v22 decorator.
pub(crate) fn is_angular_core_namespace(import_map: &ImportMap<'_>, local_name: &str) -> bool {
    import_map
        .get(&Ident::from(local_name))
        .is_some_and(|info| info.source_module.as_str() == CORE && !info.is_named_import)
}

/// Find any Angular decorator on a class and return its kind and the decorator reference.
///
/// Like ngtsc, a decorator is Angular's only when it's imported from
/// `@angular/core`, by name under any alias or through a namespace import (see
/// [`crate::directive::angular_class_decorator`]); a same-named decorator from
/// another library, a local or an undeclared one is left alone. `@Service` is
/// matched against the import map the same way. A name a local declaration
/// shadows (see [`JitDecoratorScope::binds_locally`]) isn't the import.
fn find_angular_decorator<'a>(
    class: &'a oxc_ast::ast::Class<'a>,
    import_map: &ImportMap<'a>,
    string_consts: &crate::directive::StringConsts<'_>,
    scope: JitDecoratorScope<'_>,
) -> Option<(AngularDecoratorKind, &'a oxc_ast::ast::Decorator<'a>)> {
    for decorator in &class.decorators {
        let Expression::CallExpression(call) = &decorator.expression else { continue };
        if scope.binds_locally(&call.callee) {
            continue;
        }
        let kind = match crate::directive::angular_class_decorator(decorator, string_consts) {
            Some("Component") => AngularDecoratorKind::Component,
            Some("Directive") => AngularDecoratorKind::Directive,
            Some("Pipe") => AngularDecoratorKind::Pipe,
            Some("Injectable") => AngularDecoratorKind::Injectable,
            Some("NgModule") => AngularDecoratorKind::NgModule,
            _ => {
                let from_angular_core = match &call.callee {
                    Expression::Identifier(id) => {
                        is_angular_core_export(import_map, id.name.as_str(), "Service")
                    }
                    // Namespace form `@ns.Service()`: verify `ns` is a
                    // namespace import from `@angular/core`. Without this,
                    // any `@third.Service()` from a third-party namespace
                    // import would classify as the v22 decorator.
                    Expression::StaticMemberExpression(member) => {
                        member.property.name == "Service"
                            && matches!(&member.object, Expression::Identifier(ns)
                                if is_angular_core_namespace(import_map, ns.name.as_str()))
                    }
                    _ => false,
                };
                if !from_angular_core {
                    continue;
                }
                AngularDecoratorKind::Service
            }
        };
        return Some((kind, decorator));
    }
    None
}

/// Whether `decorator`'s options object opts out of AOT compilation via
/// `jit`.
///
/// Mirrors ngtsc's `extractDirectiveMetadata` / `NgModuleDecoratorHandler.analyze`
/// (`shared.ts:176`, `ng_module/handler.ts:352`): mere presence of the `jit`
/// property forces JIT — `directive.has('jit')` — regardless of the value.
fn decorator_forces_jit<'a>(decorator: &'a oxc_ast::ast::Decorator<'a>) -> bool {
    crate::directive::class_decorator_config(decorator)
        .is_some_and(|config| crate::directive::config_property(config, "jit").is_some())
}

/// The `@Component`/`@Directive`/`@NgModule` decorator on `class` that sets
/// `jit: true`, if any.
///
/// Checked in the same order the compilation dispatch below picks a decorator:
/// `@Component` → `@Directive` → `@Pipe` → `@NgModule` → `@Service` →
/// `@Injectable`. A `@Pipe` in between stops the search because the pipe
/// branch compiles the class and upstream's `PipeHandler` has no `jit` opt-out;
/// `@Service`/`@Injectable` don't either.
fn find_jit_forced_decorator<'a>(
    class: &'a oxc_ast::ast::Class<'a>,
    string_consts: &crate::directive::StringConsts<'_>,
) -> Option<(AngularDecoratorKind, &'a oxc_ast::ast::Decorator<'a>)> {
    let decorators = &class.decorators;
    let consts = Some(string_consts);
    if let Some(decorator) = find_component_decorator(decorators, string_consts) {
        return decorator_forces_jit(decorator)
            .then_some((AngularDecoratorKind::Component, decorator));
    }
    if let Some(decorator) = find_directive_decorator(decorators, consts) {
        return decorator_forces_jit(decorator)
            .then_some((AngularDecoratorKind::Directive, decorator));
    }
    // Upstream's PipeHandler has no `jit` opt-out: a @Pipe always compiles,
    // and its presence wins the dispatch below regardless of other decorators.
    if find_pipe_decorator(decorators, consts).is_some() {
        return None;
    }
    if let Some(decorator) = find_ng_module_decorator(decorators, consts) {
        return decorator_forces_jit(decorator)
            .then_some((AngularDecoratorKind::NgModule, decorator));
    }
    None
}

/// Extract constructor parameter info for JIT ctorParameters generation.
///
/// Like Angular's JIT transform (`downlevel_decorators_transform.ts`), a
/// parameter decorator goes into `ctorParameters` only when it's Angular's,
/// imported from `@angular/core` — the gate is the import alone, not the
/// decorator name (`isAngularDecorator`, see
/// [`crate::directive::is_angular_core_decorator`]), so even `@Component()` on
/// a parameter counts, listed as written (`{ type: Inj }`,
/// `{ type: ng.Optional }`). Any other one stays a decorator of the class,
/// lowered as `__param(index, decorator)`; those are returned second, as
/// `(index, decorator text)` pairs in source order. One that is neither a name
/// nor `ns.name`, or a call of these (`@(Optional())`), is dropped; the spans
/// of those are returned third.
///
/// The params are `None` when the class has no constructor implementation; an
/// explicit constructor without parameters gives `Some(vec![])`, which ngtsc
/// still emits as `ctorParameters = () => []`. The rest parameter is listed
/// last, like any other one.
fn extract_jit_ctor_params(
    source: &str,
    class: &oxc_ast::ast::Class<'_>,
    consts: &crate::directive::StringConsts<'_>,
    scope: JitDecoratorScope<'_>,
) -> (Option<std::vec::Vec<JitCtorParam>>, std::vec::Vec<(usize, String)>, std::vec::Vec<Span>) {
    let mut other_decorators = std::vec::Vec::new();
    let mut dropped = std::vec::Vec::new();
    let Some(ctor) = crate::util::find_constructor(class) else {
        return (None, other_decorators, dropped);
    };

    let mut params = std::vec::Vec::new();
    for (index, param) in crate::util::ctor_params(&ctor.value.params).enumerate() {
        let type_name = param
            .type_annotation
            .map(|ann| jit_param_type(&ann.type_annotation, class, consts, scope.bindings));

        // Angular's decorators go into ctorParameters, by their written name.
        // The gate is the `@angular/core` import alone, like ngtsc's
        // `isAngularDecorator`: `@Component()` or a custom name imported from
        // it on a parameter counts too.
        let mut decorators = std::vec::Vec::new();
        let mut spans = std::vec::Vec::new();
        for decorator in param.decorators {
            if !crate::directive::is_angular_core_decorator(decorator, Some(consts))
                || scope.binds_locally(&decorator.expression)
            {
                // ngtsc builds the parameter anew, without the decorators that
                // its reflection host doesn't read.
                if crate::class_metadata::is_reflectable_decorator(decorator) {
                    other_decorators.push((index, scope.text(source, decorator.expression.span())));
                } else {
                    dropped.push(decorator.span);
                }
                continue;
            }
            let (callee, args) = match &decorator.expression {
                Expression::CallExpression(call) => {
                    let args = match (call.arguments.first(), call.arguments.last()) {
                        (Some(first), Some(last)) => {
                            Some(scope.text(source, Span::new(first.span().start, last.span().end)))
                        }
                        _ => None,
                    };
                    (call.callee.span(), args)
                }
                expr => (expr.span(), None),
            };
            let name = source[callee.start as usize..callee.end as usize].to_string();
            decorators.push(JitParamDecorator { name, args });
            spans.push(decorator.span);
        }

        params.push(JitCtorParam { type_name, decorators, spans });
    }

    (Some(params), other_decorators, dropped)
}

/// Extract all member decorators for JIT transformation in a single pass.
///
/// Returns two collections:
/// - Angular decorators (`@angular/core` imports) → `static propDecorators = { ... }`
/// - Non-Angular decorators → emitted as `__decorate([...], target, "name", desc)` calls
///
/// `synthesize_signal_apis` adds the decorators for `input()`, `output()`, ...
/// initializers; the third value tells whether any was added, the last has the
/// calls that can't get one.
fn extract_all_jit_member_decorators(
    source: &str,
    class: &oxc_ast::ast::Class<'_>,
    string_consts: &crate::directive::StringConsts<'_>,
    core_namespace: &str,
    synthesize_signal_apis: bool,
    scope: JitDecoratorScope<'_>,
    dropped: &mut std::vec::Vec<Span>,
) -> (
    std::vec::Vec<JitMemberDecorator>,
    std::vec::Vec<JitNonAngularMemberDecorator>,
    bool,
    std::vec::Vec<OxcDiagnostic>,
) {
    use oxc_ast::ast::{ClassElement, MethodDefinitionKind, PropertyKey};

    let mut angular_members: std::vec::Vec<JitMemberDecorator> = std::vec::Vec::new();
    let mut non_angular_members: std::vec::Vec<JitNonAngularMemberDecorator> = std::vec::Vec::new();
    let mut synthesized_any = false;
    let mut errors: std::vec::Vec<OxcDiagnostic> = std::vec::Vec::new();

    for element in &class.body.body {
        // `ambient`: a member TypeScript strips from the class body (`declare
        // x`, `abstract x`, `abstract accessor x`). Its `__decorate` names the
        // key as written, never through a temporary that the stripped member
        // would assign, on the prototype, with `void 0` (TypeScript makes it a
        // `declare` property and drops its other modifiers, `static` too).
        // `bodyless`: a method or accessor with no body (`abstract m(): void;`,
        // an overload), whose decorators TypeScript drops.
        let (key, is_static, is_property, decorators, initializer, ambient, bodyless) =
            match element {
                ClassElement::PropertyDefinition(prop) => {
                    let ambient = prop.declare || prop.r#type.is_abstract();
                    let value = prop.value.as_ref();
                    (
                        &prop.key,
                        prop.r#static && !ambient,
                        true,
                        &prop.decorators,
                        value,
                        ambient,
                        false,
                    )
                }
                ClassElement::MethodDefinition(method) => {
                    if method.kind == MethodDefinitionKind::Constructor {
                        continue;
                    }
                    let bodyless = method.value.body.is_none();
                    (&method.key, method.r#static, false, &method.decorators, None, false, bodyless)
                }
                ClassElement::AccessorProperty(accessor) => {
                    let ambient = accessor.r#type.is_abstract();
                    let is_static = accessor.r#static && !ambient;
                    (&accessor.key, is_static, ambient, &accessor.decorators, None, ambient, false)
                }
                _ => continue,
            };
        // TypeScript lowers these, Angular's too: ngtsc only reads those of a
        // constructor. Those of a setter without other decorators are dropped.
        let mut param_decorator_texts = std::vec::Vec::new();
        let is_setter =
            matches!(element, ClassElement::MethodDefinition(method) if method.kind.is_set());
        if let ClassElement::MethodDefinition(method) = element
            && !bodyless
        {
            for (index, param) in crate::util::ctor_params(&method.value.params).enumerate() {
                param_decorator_texts.extend(
                    param
                        .decorators
                        .iter()
                        .map(|decorator| (index, scope.text(source, decorator.expression.span()))),
                );
            }
        }
        let member_metadata =
            || scope.metadata.map(|types| types.of_member(class, element)).unwrap_or_default();
        // The initializer, if ngtsc looks for an initializer API in it.
        let signal_initializer = initializer.filter(|init| {
            synthesize_signal_apis
                && !scope.binds_locally(crate::directive::unwrap_initializer_api_expr(
                    init,
                    scope.angular_version,
                ))
        });
        // A lone surrogate (`'\uD800'`) in a string key is stored as
        // [`crate::util::lone_surrogate`] describes.
        let (member_name, quoted_key) = match key {
            PropertyKey::StaticIdentifier(id) => (id.name.to_string(), false),
            PropertyKey::StaticStringLiteral(s) | PropertyKey::StringLiteral(s) => {
                (js_str_to_str(s.value).into_owned(), true)
            }
            // A private name can't be decorated, nor be an input, output or
            // query: only the error for that is of interest.
            PropertyKey::PrivateIdentifier(id) => {
                if let Some(init) = signal_initializer
                    && let Err(error) = synthesize_signal_api_decorators(
                        source,
                        element,
                        init,
                        &id.name,
                        &rustc_hash::FxHashSet::default(),
                        string_consts,
                        core_namespace,
                        scope.angular_version,
                    )
                {
                    errors.push(error);
                }
                continue;
            }
            _ => {
                // Any other name (`1`, `[key]`) is one ngtsc's
                // `transformClassElement` can't analyze: it leaves every
                // decorator of the member to TypeScript's own `__decorate`
                // emit, and there are no initializer API decorators
                // (`reflectClassMember` gives no member).
                if decorators.is_empty() && (param_decorator_texts.is_empty() || is_setter)
                    || bodyless
                {
                    continue;
                }
                // A literal key, or any key of an `ambient` member, is emitted
                // as written (`1`, `[`a`]`), any other computed key goes
                // through a temporary.
                let key = match key.as_expression().filter(|_| !ambient) {
                    Some(
                        Expression::NumericLiteral(_)
                        | Expression::BigIntLiteral(_)
                        | Expression::BooleanLiteral(_)
                        | Expression::NullLiteral(_)
                        | Expression::ThisExpression(_),
                    )
                    | None => JitMemberKey::Literal(scope.text(source, key.span())),
                    Some(Expression::TemplateLiteral(t)) if t.expressions.is_empty() => {
                        JitMemberKey::Literal(scope.text(source, key.span()))
                    }
                    Some(expr) => JitMemberKey::Temp(expr.span().start),
                };
                non_angular_members.push(JitNonAngularMemberDecorator {
                    key,
                    is_static,
                    is_property,
                    decorator_texts: decorators
                        .iter()
                        .map(|decorator| scope.text(source, decorator.expression.span()))
                        .collect(),
                    param_decorator_texts,
                    metadata: member_metadata(),
                });
                continue;
            }
        };

        let mut angular_decs: std::vec::Vec<JitParamDecorator> = std::vec::Vec::new();
        let mut angular_spans: std::vec::Vec<Span> = std::vec::Vec::new();
        let mut unread_spans: std::vec::Vec<Span> = std::vec::Vec::new();
        // The other decorators, and whether ngtsc's reflection host reads
        // each one.
        let mut non_angular_texts: std::vec::Vec<(String, bool)> = std::vec::Vec::new();
        let mut explicit_field_decorators: rustc_hash::FxHashSet<String> =
            rustc_hash::FxHashSet::default();

        for decorator in decorators {
            let (callee, call_args) = match &decorator.expression {
                Expression::CallExpression(call) => {
                    let args = if call.arguments.is_empty() {
                        None
                    } else {
                        let start = call.arguments.first().unwrap().span().start;
                        let end = call.arguments.last().unwrap().span().end;
                        Some(scope.text(source, Span::new(start, end)))
                    };
                    (&call.callee, args)
                }
                expr => (expr, None),
            };
            if !crate::class_metadata::is_reflectable_decorator(decorator) {
                non_angular_texts.push((scope.text(source, decorator.expression.span()), false));
                unread_spans.push(decorator.span);
                continue;
            }

            // A local declaration shadowing the import makes it another decorator.
            let shadowed = scope.binds_locally(callee);
            if let Some(field) =
                crate::directive::angular_member_decorator(decorator, Some(string_consts))
                    .filter(|_| !shadowed)
            {
                // Angular field decorator (imported from `@angular/core`) → goes into
                // propDecorators, referenced as written (`In`, `core.Input`), like ngtsc.
                explicit_field_decorators.insert(field.to_string());
                let name =
                    source[callee.span().start as usize..callee.span().end as usize].to_string();
                angular_decs.push(JitParamDecorator { name, args: call_args });
                angular_spans.push(decorator.span);
            } else if !shadowed
                && crate::directive::is_angular_core_decorator(decorator, Some(string_consts))
            {
                // Any other `@angular/core` decorator on a member (`@Inject`,
                // `@Optional`, `@Attribute`, even `@Component`) also goes into
                // propDecorators: ngtsc's `isAngularDecorator` checks only the
                // import, not the decorator name.
                let name =
                    source[callee.span().start as usize..callee.span().end as usize].to_string();
                angular_decs.push(JitParamDecorator { name, args: call_args });
                angular_spans.push(decorator.span);
            } else {
                // Non-Angular decorator (another module's `@Input` or `@Inject`
                // too) → goes into __decorate() call
                non_angular_texts.push((scope.text(source, decorator.expression.span()), true));
            }
        }

        // Signal initializer-API lowering: synthesize @Input / @Output / @ViewChild / etc.
        // decorators from `input()`, `output()`, `model()`, `viewChild*()`, `contentChild*()`
        // initializers so the runtime JIT facade can discover them via `propDecorators`.
        // Mirrors `packages/compiler-cli/src/ngtsc/transform/jit/src/initializer_api_transforms/`.
        // When an explicit matching decorator already exists, the explicit one wins.
        if let Some(init) = signal_initializer {
            let synthesized = synthesize_signal_api_decorators(
                source,
                element,
                init,
                &member_name,
                &explicit_field_decorators,
                string_consts,
                core_namespace,
                scope.angular_version,
            )
            .unwrap_or_else(|error| {
                errors.push(error);
                std::vec::Vec::new()
            });
            // Upstream inserts the synthesized decorator ahead of the member's
            // existing decorators (`[newDecorator, ...member.node.modifiers]`),
            // so it precedes any explicit ones in `propDecorators`.
            synthesized_any |= !synthesized.is_empty();
            angular_decs.splice(0..0, synthesized);
        }

        let lowers_angular = !angular_decs.is_empty();
        if lowers_angular {
            // ngtsc lists only the members with an identifier for a name, and
            // no `accessor`: the others stay for TypeScript's `__decorate`. At
            // runtime `propDecorators` hides what that writes
            // (`_ownPropMetadata`), so `@Input() 'a-b'` next to `@Input() a` is
            // no input there. Oxc lists every member with a static name.
            dropped.append(&mut unread_spans);
            angular_members.push(JitMemberDecorator {
                member_name: member_name.clone(),
                quoted_key,
                decorators: angular_decs,
                spans: angular_spans,
            });
        }

        // ngtsc's reflection host doesn't read a decorator that isn't a name
        // or `ns.name` (`@(Register as any)`), so `transformClassElement`
        // drops it from a member it lowers Angular decorators of, and leaves
        // it to TypeScript's `__decorate` on any other member.
        let decorator_texts: std::vec::Vec<String> = non_angular_texts
            .into_iter()
            .filter(|(_, read)| !bodyless && (*read || !lowers_angular))
            .map(|(text, _)| text)
            .collect();
        if !decorator_texts.is_empty() || !(param_decorator_texts.is_empty() || is_setter) {
            // ngtsc rebuilds a member it lowers Angular decorators of, and
            // TypeScript then emits a `declare` one as a field that keeps
            // `static`: the other decorators target the class.
            let is_static = is_static
                || (lowers_angular
                    && matches!(element, ClassElement::PropertyDefinition(prop) if prop.r#static));
            non_angular_members.push(JitNonAngularMemberDecorator {
                key: JitMemberKey::Name(member_name),
                is_static,
                is_property,
                decorator_texts,
                param_decorator_texts,
                metadata: member_metadata(),
            });
        }
    }

    (angular_members, non_angular_members, synthesized_any, errors)
}

/// The initializer APIs ngtsc's JIT transform lowers to decorators.
const INITIALIZER_APIS: [crate::directive::InitializerApi; 8] = {
    let [view_child, view_children, content_child, content_children] = crate::directive::QUERY_APIS;
    [
        crate::directive::INPUT_API,
        crate::directive::OUTPUT_API,
        crate::directive::OUTPUT_FROM_OBSERVABLE_API,
        view_child,
        view_children,
        content_child,
        content_children,
        crate::directive::MODEL_API,
    ]
};

/// Namespace alias under which `@angular/core` is imported when JIT synthesis needs
/// to reference decorator names that the user didn't import (e.g. `Input` for a
/// `@Component` that uses `input()` but didn't import the capital-letter decorator).
///
/// Matches ngc's `createSyntheticAngularCoreDecoratorAccess`, which emits
/// `i0.Input` / `i0.Output` / etc. backed by `import * as i0 from "@angular/core"`.
/// Without this prefixing, the synthesized `static propDecorators` would reference
/// an undefined identifier and throw `ReferenceError` at module-evaluation time.
pub(crate) const JIT_ANGULAR_CORE_NS: &str = crate::r3::CORE_ALIAS;

/// Identifiers referenced inside constructor parameters — types and
/// decorators. Used for jit-forced classes, whose parameters are re-emitted
/// as `ctorParameters`/`__param` entries and therefore keep their imports
/// live (TypeScript's import elision likewise sees the rewritten AST).
#[derive(Default)]
struct JitCtorParamIdentifiers<'a>(rustc_hash::FxHashSet<&'a str>);

impl<'a> oxc_ast_visit::Visit<'a> for JitCtorParamIdentifiers<'a> {
    fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
        self.0.insert(it.name.as_str());
    }
}

/// Identifier references inside a class's decorators — the class's own,
/// its members', and its constructor parameters'. Downleveled metadata
/// (`ɵsetClassMetadata`, `ctorParameters`, `propDecorators`, `__decorate`)
/// re-emits those references as values, so the imports stay live even
/// though the analyzer only saw them in removable positions — the same
/// imports TypeScript's elision keeps on ngtsc's rewritten AST.
#[derive(Default)]
struct DecoratorIdentifiers<'a>(rustc_hash::FxHashSet<&'a str>);

impl<'a> oxc_ast_visit::Visit<'a> for DecoratorIdentifiers<'a> {
    fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
        self.0.insert(it.name.as_str());
    }
}

/// The declared classes that `isStaticallyExported` finds no export of: neither `export` before the
/// class, also in a namespace, nor an `export { Name }` or `export default Name` of the file.
fn non_exported_classes(
    program: &Program<'_>,
    declared_classes: &[crate::util::DeclaredClass<'_, '_>],
) -> FxHashSet<Span> {
    #[derive(Default)]
    struct Exported(FxHashSet<Span>);
    impl<'a> oxc_ast_visit::Visit<'a> for Exported {
        fn visit_export_declaration(&mut self, export: &oxc_ast::ast::ExportDeclaration<'a>) {
            if let Declaration::ClassDeclaration(class) = &export.declaration {
                self.0.insert(class.span);
            }
            oxc_ast_visit::walk::walk_export_declaration(self, export);
        }
        fn visit_export_default_declaration(
            &mut self,
            export: &oxc_ast::ast::ExportDefaultDeclaration<'a>,
        ) {
            if let ExportDefaultDeclarationKind::ClassDeclaration(class) = &export.declaration {
                self.0.insert(class.span);
            }
            oxc_ast_visit::walk::walk_export_default_declaration(self, export);
        }
    }
    let mut exported = Exported::default();
    oxc_ast_visit::Visit::visit_program(&mut exported, program);

    let mut names = FxHashSet::default();
    for stmt in &program.body {
        match stmt {
            Statement::ExportNamedDeclaration(export) => {
                names.extend(
                    export.specifiers.iter().map(|specifier| specifier.local.name().as_str()),
                );
            }
            Statement::ExportDefaultDeclaration(export) => {
                if let ExportDefaultDeclarationKind::Identifier(id) = &export.declaration {
                    names.insert(id.name.as_str());
                }
            }
            _ => {}
        }
    }
    let is_exported = |site: &crate::util::DeclaredClass<'_, '_>| {
        exported.0.contains(&site.class.span)
            || (!site.nested
                && site.class.id.as_ref().is_some_and(|id| names.contains(id.name.as_str())))
    };
    declared_classes.iter().filter(|site| !is_exported(site)).map(|site| site.class.span).collect()
}

/// Whether ngtsc analyzes `class` and then leaves it as written, for
/// `compileNonExportedClasses: false`: when it is not exported nor standalone.
fn is_left_as_written<'a>(
    non_exported: &FxHashSet<Span>,
    class: &'a oxc_ast::ast::Class<'a>,
    consts: &crate::directive::StringConsts<'a>,
    options: &TransformOptions,
) -> bool {
    non_exported.contains(&class.span)
        && !is_standalone_declarable(class, consts, options.implicit_standalone())
}

/// The metadata of the `@Injectable` that ngtsc compiles for `class`. That handler doesn't know
/// that a class is standalone, so `compileNonExportedClasses: false` leaves it out next to a
/// component that compiles.
fn compiled_injectable_metadata<'a>(
    non_exported: &FxHashSet<Span>,
    allocator: &'a Allocator,
    class: &'a oxc_ast::ast::Class<'a>,
    source: &'a str,
    consts: &crate::directive::StringConsts<'a>,
) -> Option<crate::injectable::InjectableMetadata<'a>> {
    if non_exported.contains(&class.span) {
        return None;
    }
    extract_injectable_metadata_in(allocator, class, Some(source), Some(consts))
}

/// Identifier references inside every decorator on `class` and its
/// members — the pieces `emit_class_metadata` or `__decorate` re-emit.
fn collect_decorator_identifiers<'a>(
    class: &'a oxc_ast::ast::Class<'a>,
) -> rustc_hash::FxHashSet<&'a str> {
    use oxc_ast_visit::Visit;
    let mut identifiers = DecoratorIdentifiers::default();
    for decorator in &class.decorators {
        identifiers.visit_decorator(decorator);
    }
    for element in &class.body.body {
        match element {
            oxc_ast::ast::ClassElement::MethodDefinition(method) => {
                for decorator in &method.decorators {
                    identifiers.visit_decorator(decorator);
                }
                for param in crate::util::ctor_params(&method.value.params) {
                    for decorator in param.decorators {
                        identifiers.visit_decorator(decorator);
                    }
                }
            }
            oxc_ast::ast::ClassElement::PropertyDefinition(property) => {
                for decorator in &property.decorators {
                    identifiers.visit_decorator(decorator);
                }
            }
            oxc_ast::ast::ClassElement::AccessorProperty(property) => {
                for decorator in &property.decorators {
                    identifiers.visit_decorator(decorator);
                }
            }
            oxc_ast::ast::ClassElement::StaticBlock(_)
            | oxc_ast::ast::ClassElement::TSIndexSignature(_) => {}
        }
    }
    identifiers.0
}

/// What the names in a nested class's metadata resolve to.
struct NestedScope<'a> {
    consts: crate::directive::StringConsts<'a>,
    /// The file's imports without those that something around the class
    /// shadows, if any are.
    import_map: Option<ImportMap<'a>>,
}

/// The [`NestedScope`]s of a file's classes, by the scope each is declared in.
#[derive(Default)]
struct NestedScopes<'a> {
    scopes: FxHashMap<oxc_syntax::scope::ScopeId, NestedScope<'a>>,
    /// The scope of each class that has one, by the class's span.
    classes: FxHashMap<Span, oxc_syntax::scope::ScopeId>,
}

impl<'a> NestedScopes<'a> {
    fn of(&self, class: &oxc_ast::ast::Class<'_>) -> Option<&NestedScope<'a>> {
        self.scopes.get(self.classes.get(&class.span)?)
    }

    /// The consts and imports for `class`, those of the `file` unless it has a
    /// scope of its own.
    fn names<'s>(
        &'s self,
        class: &oxc_ast::ast::Class<'_>,
        file: (&'s crate::directive::StringConsts<'a>, &'s ImportMap<'a>),
    ) -> (&'s crate::directive::StringConsts<'a>, &'s ImportMap<'a>) {
        self.of(class)
            .map_or(file, |scope| (&scope.consts, scope.import_map.as_ref().unwrap_or(file.1)))
    }

    /// Whether the output of `class` depends on the scope it's in. An HMR update
    /// of it would throw: it's a module, where a local class has no binding.
    fn has_local_values(&self, class: &oxc_ast::ast::Class<'_>) -> bool {
        self.classes.contains_key(&class.span)
    }
}

/// The scopes of the classes of `declared` whose metadata doesn't read just
/// the file's top-level bindings (see [`reads_enclosing`]).
fn nested_scopes<'a>(
    program: &'a oxc_ast::ast::Program<'a>,
    declared: &[crate::util::DeclaredClass<'a, 'a>],
    semantic: &'a oxc_semantic::Semantic<'a>,
    string_consts: &crate::directive::StringConsts<'a>,
    import_map: &ImportMap<'a>,
) -> NestedScopes<'a> {
    let mut nested = NestedScopes::default();
    let scoping = semantic.scoping();
    // Each scope a class is declared in, by the first class there.
    let mut scopes = Vec::new();
    let mut seen = FxHashSet::default();
    for site in declared.iter().filter(|site| site.nested) {
        let class = site.class;
        if !reads_enclosing(class, semantic, string_consts) {
            continue;
        }
        let Some(scope) = class.scope_id.get().and_then(|id| scoping.scope_parent_id(id)) else {
            continue;
        };
        nested.classes.insert(class.span, scope);
        if seen.insert(scope) {
            scopes.push((class.span, scope));
        }
    }
    if scopes.is_empty() {
        return nested;
    }
    let views = crate::directive::FileScope::nested(program, &scopes, scoping);
    nested.scopes.extend(scopes.into_iter().zip(views).map(|((_, id), scope)| {
        let import_map = (!scope.hidden().is_empty()).then(|| {
            let mut import_map = import_map.clone();
            import_map.retain(|name, _| !scope.hidden().contains(name.as_str()));
            import_map
        });
        (id, NestedScope { consts: string_consts.nested(scope), import_map })
    }));
    nested
}

/// Whether a class nested in a function or block reads a binding of it in its
/// Angular metadata: in its decorators, an initializer API's arguments, or the
/// constructor's parameter types. Only one that does needs its own
/// [`NestedScope`].
fn reads_enclosing(
    class: &oxc_ast::ast::Class<'_>,
    semantic: &oxc_semantic::Semantic<'_>,
    string_consts: &crate::directive::StringConsts<'_>,
) -> bool {
    use oxc_ast_visit::Visit;
    struct LocalReads<'s, 'c> {
        scoping: &'s oxc_semantic::Scoping,
        string_consts: &'s crate::directive::StringConsts<'c>,
        class_span: Span,
        class_name: Option<Span>,
        is_ng_module: bool,
        // Reading a constructor parameter type: the DI token.
        types: bool,
        // Inside a namespace, whose other bodies can export a name oxc finds
        // no binding for, or that of the file's top level.
        in_namespace: bool,
        found: bool,
    }
    impl<'a> Visit<'a> for LocalReads<'_, '_> {
        fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
            let scoping = self.scoping;
            let Some(reference) = it.reference_id.get().map(|id| scoping.get_reference(id)) else {
                return;
            };
            let Some(symbol) = reference.symbol_id() else {
                self.found |= self.in_namespace;
                return;
            };
            if !self.types && reference.is_type() {
                return;
            }
            if self.in_namespace
                && scoping.symbol_scope_id(symbol) == scoping.root_scope_id()
                && self.string_consts.scope().is_exported_around(self.class_span, &it.name)
            {
                self.found = true;
                return;
            }
            // Bindings inside the metadata (`useFactory: (dep) => ...`) are not
            // the enclosing scope's. The class's own name is, but it only
            // matters when the file has another binding of that name, and for
            // an NgModule that imports or exports itself.
            let span = scoping.symbol_span(symbol);
            if scoping.symbol_scope_id(symbol) == scoping.root_scope_id()
                || (self.class_span.contains_inclusive(span)
                    && !(self.class_name == Some(span)
                        && (self.is_ng_module || scoping.get_root_binding(it.name).is_some())))
            {
                return;
            }
            self.found = true;
        }
        // A static member of the class itself (`template: Host.tpl`) has to be
        // read.
        fn visit_member_expression(&mut self, it: &oxc_ast::ast::MemberExpression<'a>) {
            if let Expression::Identifier(id) = it.object()
                && let Some(reference) = id.reference_id.get()
                && let Some(symbol) = self.scoping.get_reference(reference).symbol_id()
                && self.class_name == Some(self.scoping.symbol_span(symbol))
            {
                self.found = true;
            }
            oxc_ast_visit::walk::walk_member_expression(self, it);
        }
        // The token is the type's name, not its type arguments.
        fn visit_ts_type_reference(&mut self, it: &oxc_ast::ast::TSTypeReference<'a>) {
            self.visit_ts_type_name(&it.type_name);
        }
    }

    let scoping = semantic.scoping();
    let mut reads = LocalReads {
        scoping,
        string_consts,
        class_span: class.span,
        class_name: class.id.as_ref().map(|id| id.span),
        is_ng_module: crate::directive::find_angular_class_decorator(
            &class.decorators,
            "NgModule",
            string_consts,
        )
        .is_some(),
        types: false,
        in_namespace: class.scope_id.get().is_some_and(|id| {
            scoping.scope_ancestors(id).any(|id| scoping.scope_flags(id).is_ts_module_block())
        }),
        found: false,
    };
    for decorator in &class.decorators {
        reads.visit_decorator(decorator);
    }
    if let Some(constructor) = crate::util::find_constructor(class) {
        reads.types = true;
        for param in crate::util::ctor_params(&constructor.value.params) {
            if let Some(annotation) = param.type_annotation {
                reads.visit_ts_type_annotation(annotation);
            }
        }
        reads.types = false;
    }
    for element in &class.body.body {
        match element {
            oxc_ast::ast::ClassElement::MethodDefinition(method) => {
                for decorator in &method.decorators {
                    reads.visit_decorator(decorator);
                }
                for param in crate::util::ctor_params(&method.value.params) {
                    for decorator in param.decorators {
                        reads.visit_decorator(decorator);
                    }
                }
            }
            oxc_ast::ast::ClassElement::PropertyDefinition(property) => {
                for decorator in &property.decorators {
                    reads.visit_decorator(decorator);
                }
                let version = string_consts.angular_version();
                if let Some(Expression::CallExpression(call)) = property
                    .value
                    .as_ref()
                    .map(|value| crate::directive::unwrap_initializer_api_expr(value, version))
                    && crate::directive::initializer_api(
                        &call.callee,
                        Some(string_consts),
                        &INITIALIZER_APIS,
                    )
                    .is_some()
                {
                    // The callee too: an enclosing `input` shadows the
                    // imported one, and the field is no input then.
                    reads.visit_expression(&call.callee);
                    reads.visit_arguments(&call.arguments);
                }
            }
            oxc_ast::ast::ClassElement::AccessorProperty(property) => {
                for decorator in &property.decorators {
                    reads.visit_decorator(decorator);
                }
            }
            oxc_ast::ast::ClassElement::StaticBlock(_)
            | oxc_ast::ast::ClassElement::TSIndexSignature(_) => {}
        }
    }
    reads.found
}

/// Collects the identifiers of a file that a generated namespace alias can collide
/// with (see [`is_like_alias`]).
#[derive(Default)]
struct FileIdentifiers {
    /// All of them, and the string names of properties, as TypeScript's parser
    /// collects them.
    all: rustc_hash::FxHashSet<String>,
    /// Those that name or read a binding: `isNonBindingName` is false for them.
    bindings: rustc_hash::FxHashSet<String>,
}

impl FileIdentifiers {
    /// The name of a property, a label, an import or export of another module, ...
    fn add(&mut self, name: &str) {
        if is_like_alias(name) {
            self.all.insert(name.to_string());
        }
    }

    fn add_binding(&mut self, name: &str) {
        if is_like_alias(name) {
            self.all.insert(name.to_string());
            self.bindings.insert(name.to_string());
        }
    }
}

/// Whether `name` can be one of the namespace aliases the compiler generates: `i0`,
/// `i1`, ..., and `i0_1`, `i0_2`, ... for one that is taken.
fn is_like_alias(name: &str) -> bool {
    matches!(name.as_bytes(), [b'i', b'0'..=b'9', rest @ ..]
        if rest.iter().all(|byte| byte.is_ascii_digit() || *byte == b'_'))
}

/// Whether a word of `source` [`is_like_alias`], or may be one that is written with a `\u` escape.
/// `i18n` is none.
fn has_word_like_alias(source: &str) -> bool {
    let source = source.as_bytes();
    let in_word = |byte: &u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$');
    memchr::memchr2_iter(b'i', b'\\', source).any(|at| match &source[at..] {
        [b'\\', b'u', ..] => true,
        [b'i', b'0'..=b'9', rest @ ..] => {
            !source[..at].last().is_some_and(in_word)
                && rest
                    .iter()
                    .take_while(|byte| in_word(byte))
                    .all(|byte| byte.is_ascii_digit() || *byte == b'_')
        }
        _ => false,
    })
}

impl<'a> oxc_ast_visit::Visit<'a> for FileIdentifiers {
    fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
        self.add_binding(&it.name);
    }
    fn visit_binding_identifier(&mut self, it: &oxc_ast::ast::BindingIdentifier<'a>) {
        self.add_binding(&it.name);
    }
    fn visit_identifier_name(&mut self, it: &oxc_ast::ast::IdentifierName<'a>) {
        self.add(&it.name);
    }
    fn visit_label_identifier(&mut self, it: &oxc_ast::ast::LabelIdentifier<'a>) {
        self.add(&it.name);
    }
    fn visit_property_key(&mut self, it: &oxc_ast::ast::PropertyKey<'a>) {
        if let oxc_ast::ast::PropertyKey::StaticStringLiteral(name) = it {
            self.add(name.value.as_str().unwrap_or_default());
        }
        oxc_ast_visit::walk::walk_property_key(self, it);
    }
    fn visit_computed_member_expression(
        &mut self,
        it: &oxc_ast::ast::ComputedMemberExpression<'a>,
    ) {
        if let Expression::StringLiteral(name) = &it.expression {
            self.add(name.value.as_str().unwrap_or_default());
        }
        oxc_ast_visit::walk::walk_computed_member_expression(self, it);
    }
    // The nodes below are no property names to `isNonBindingName`.
    fn visit_ts_index_signature_name(&mut self, it: &oxc_ast::ast::TSIndexSignatureName<'a>) {
        self.add_binding(&it.name);
        oxc_ast_visit::walk::walk_ts_index_signature_name(self, it);
    }
    fn visit_ts_import_type_qualifier(&mut self, it: &oxc_ast::ast::TSImportTypeQualifier<'a>) {
        if let oxc_ast::ast::TSImportTypeQualifier::Identifier(name) = it {
            self.add_binding(&name.name);
        }
        oxc_ast_visit::walk::walk_ts_import_type_qualifier(self, it);
    }
    fn visit_import_declaration(&mut self, it: &oxc_ast::ast::ImportDeclaration<'a>) {
        for attribute in it.with_clause.iter().flat_map(|with| &with.with_entries) {
            if let oxc_ast::ast::ImportAttributeKey::Identifier(name) = &attribute.key {
                self.add_binding(&name.name);
            }
        }
        oxc_ast_visit::walk::walk_import_declaration(self, it);
    }
    fn visit_jsx_identifier(&mut self, it: &oxc_ast::ast::JSXIdentifier<'a>) {
        self.add(&it.name);
    }
    fn visit_jsx_element_name(&mut self, it: &oxc_ast::ast::JSXElementName<'a>) {
        if let oxc_ast::ast::JSXElementName::Identifier(name) = it {
            self.add_binding(&name.name);
        }
        oxc_ast_visit::walk::walk_jsx_element_name(self, it);
    }
}

/// The identifiers the file declares or references that a generated namespace
/// alias can collide with.
///
/// One walk collects both sets, and only for a file with a word that looks like
/// an alias.
fn file_identifiers(
    program: &oxc_ast::ast::Program<'_>,
    angular_version: Option<AngularVersion>,
) -> FileNames {
    let mut found = FileIdentifiers::default();
    if has_word_like_alias(program.source_text) {
        oxc_ast_visit::Visit::visit_program(&mut found, program);
    }
    let FileIdentifiers { all: identifiers, bindings } = found;
    let free = if angular_version.is_none_or(|v| v.aliases_ignore_property_names()) {
        identifiers.difference(&bindings).cloned().collect()
    } else {
        rustc_hash::FxHashSet::default()
    };
    FileNames { identifiers, free }
}

/// The local name of the last non-type-only `import * as ns from
/// '@angular/core'` in the file, like the namespace reuse in ngc's
/// `reuse_source_file_imports.ts`.
fn reused_angular_core_namespace<'a>(
    program: &'a oxc_ast::ast::Program<'a>,
    allocator: &'a Allocator,
) -> Option<Ident<'a>> {
    for stmt in program.body.iter().rev() {
        let Statement::ImportDeclaration(import) = stmt else { continue };
        if import.source.value != CORE || import.import_kind.is_type() {
            continue;
        }
        let namespace = import.specifiers.iter().flatten().find_map(|spec| match spec {
            ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => Some(ns.local.name),
            _ => None,
        });
        if let Some(namespace) = namespace {
            return Some(Ident::from_in(namespace.as_str(), &allocator));
        }
    }
    None
}

/// The namespace JIT synthesis references `@angular/core` through, and whether
/// the file already imports it, like ngc's `ImportManager`: the last
/// `import * as x from '@angular/core'` that isn't type-only is reused;
/// otherwise a new [`JIT_ANGULAR_CORE_NS`] import, renamed `i0_1`, `i0_2`, ...
/// while the file uses that identifier anywhere (an `input as i0` import, a
/// `const i0`, ...), so the added import can't redeclare it.
fn jit_angular_core_namespace<'a>(
    program: &'a oxc_ast::ast::Program<'a>,
    allocator: &'a Allocator,
    angular_version: Option<AngularVersion>,
) -> (Ident<'a>, bool) {
    if let Some(namespace) = reused_angular_core_namespace(program, allocator) {
        return (namespace, true);
    }

    let name = file_identifiers(program, angular_version).unique(JIT_ANGULAR_CORE_NS);
    (Ident::from_in(name, &allocator), false)
}

/// Inspect a property initializer; if it matches a recognized signal initializer API,
/// return the synthesized `propDecorators` entries that JIT runtime needs.
///
/// `existing` contains the names of explicit field decorators already present on the
/// property (e.g. `Input`, `Output`); we skip synthesis when the user-authored decorator
/// already covers the binding (matches upstream behavior — explicit decorator wins).
///
/// Synthesized decorator names are prefixed with `core_namespace` (e.g. `i0.Input`,
/// see [`jit_angular_core_namespace`]). The caller is responsible for emitting the
/// matching `import * as i0 from "@angular/core"` when any synthesis occurred.
///
/// A call ngtsc's transform throws for (on a private member, with options it
/// can't read, ...) gives that error.
#[expect(clippy::too_many_arguments)]
fn synthesize_signal_api_decorators(
    source: &str,
    element: &oxc_ast::ast::ClassElement<'_>,
    initializer: &Expression<'_>,
    field_name: &str,
    existing: &rustc_hash::FxHashSet<String>,
    string_consts: &crate::directive::StringConsts<'_>,
    core_namespace: &str,
    angular_version: Option<AngularVersion>,
) -> Result<std::vec::Vec<JitParamDecorator>, OxcDiagnostic> {
    use crate::directive::{
        INPUT_API, IO_ACCESS, MODEL_API, OUTPUT_API, OUTPUT_FROM_OBSERVABLE_API, QUERY_ACCESS,
        QUERY_APIS,
    };

    const NONE: std::vec::Vec<JitParamDecorator> = std::vec::Vec::new();
    let Expression::CallExpression(call) =
        crate::directive::unwrap_initializer_api_expr(initializer, angular_version)
    else {
        return Ok(NONE);
    };
    let apis = INITIALIZER_APIS;
    let Some((api, required)) =
        crate::directive::initializer_api(&call.callee, Some(string_consts), &apis)
    else {
        return Ok(NONE);
    };

    // An explicit decorator of the kind this would add wins; `model()` is an
    // input and an output, and any query decorator covers any query.
    let (decorated, access): (&[&str], _) = if api == INPUT_API {
        (&["Input"], IO_ACCESS)
    } else if api == MODEL_API {
        (&["Input", "Output"], IO_ACCESS)
    } else if api == OUTPUT_API || api == OUTPUT_FROM_OBSERVABLE_API {
        (&["Output"], IO_ACCESS)
    } else {
        (&["ViewChild", "ViewChildren", "ContentChild", "ContentChildren"], QUERY_ACCESS)
    };
    if decorated.iter().any(|name| existing.contains(*name)) {
        return Ok(NONE);
    }

    if required && (api == OUTPUT_API || api == OUTPUT_FROM_OBSERVABLE_API) {
        return Err(ng_error(
            ErrorCode::InitializerApiNoRequiredFunction,
            "Output does not support \".required()\".",
        )
        .with_label(call.span));
    }
    if let oxc_ast::ast::ClassElement::PropertyDefinition(property) = element {
        let level = crate::directive::member_access_level(
            &property.key,
            property.accessibility,
            property.readonly,
        );
        if let Some(error) =
            crate::directive::initializer_api_access_error(api, level, access, call)
        {
            return Err(error.into());
        }
    }

    let decorator = |name: &str, args: String| JitParamDecorator {
        name: format!("{core_namespace}.{name}"),
        args: Some(args),
    };
    if QUERY_APIS.contains(&api) {
        if let Some(error) = crate::directive::signal_query_call_error(call) {
            return Err(error.into());
        }
        // Mirror ngc query lowering: positional args carry over; isSignal is folded into
        // the options object (spreading the existing options if present).
        let text = |span: Span| &source[span.start as usize..span.end as usize];
        let Some(locator) = call.arguments.first() else { return Ok(NONE) };
        let locator = text(locator.span());
        let args = match call.arguments.get(1) {
            Some(options) => {
                format!("{locator}, {{ ...{}, isSignal: true }}", text(options.span()))
            }
            None => format!("{locator}, {{ isSignal: true }}"),
        };
        // `viewChild` and friends are named like their decorators.
        let (function, _) = api;
        let name = format!("{}{}", function[..1].to_ascii_uppercase(), &function[1..]);
        return Ok(std::vec::Vec::from([decorator(&name, args)]));
    }

    // The options come first for `output()` and the `.required` forms, which
    // have no initial value, and second otherwise.
    let options_index = usize::from(!required && api != OUTPUT_API);
    let alias = crate::directive::literal_alias(call, options_index)?;
    let alias = escape_js_string(alias.as_deref().unwrap_or(field_name));
    if api == OUTPUT_API || api == OUTPUT_FROM_OBSERVABLE_API {
        return Ok(std::vec::Vec::from([decorator("Output", format!("\"{alias}\""))]));
    }
    let transform = if api == INPUT_API
        && angular_version.is_some_and(|v| v.jit_signal_inputs_have_transform())
    {
        ", transform: undefined"
    } else {
        ""
    };
    let input = decorator(
        "Input",
        format!("{{ isSignal: true, alias: \"{alias}\", required: {required}{transform} }}"),
    );
    Ok(if api == MODEL_API {
        std::vec::Vec::from([input, decorator("Output", format!("\"{alias}Change\""))])
    } else {
        std::vec::Vec::from([input])
    })
}

/// Whether ngtsc's initializer API transform (`transform.ts`) looks at `class`:
/// a named `@Component` or `@Directive` class.
fn initializer_apis_are_lowered(
    class: &oxc_ast::ast::Class<'_>,
    kind: AngularDecoratorKind,
) -> bool {
    class.id.is_some()
        && matches!(kind, AngularDecoratorKind::Component | AngularDecoratorKind::Directive)
}

/// The `input()` fields of the jit-forced `@Component`/`@Directive` classes,
/// which ngtsc's JIT `signalInputsTransform`
/// (`initializer_api_transforms/input_function.ts`) gives an `@Input`
/// decorator. Before 22.3.0-next.3 it rebuilds the field with `member.name`, a
/// string, before the signal `debugName` transform runs, so there
/// `node.name.getText()` throws and the field keeps no `debugName`. `model()`
/// and the query functions keep the name node (as `input()` does since then),
/// and a field with its own `@Input` is left alone.
fn jit_signal_input_fields(
    program: &oxc_ast::ast::Program<'_>,
    string_consts: &crate::directive::StringConsts<'_>,
) -> rustc_hash::FxHashSet<Span> {
    use oxc_ast::ast::ClassElement;

    let mut fields = rustc_hash::FxHashSet::default();
    for stmt in &program.body {
        let class = match stmt {
            Statement::ClassDeclaration(class) => class.as_ref(),
            Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(class) => class.as_ref(),
                _ => continue,
            },
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::ClassDeclaration(class) => class.as_ref(),
                _ => continue,
            },
            _ => continue,
        };
        // Upstream's visitor only rewrites a named class.
        if class.id.is_none()
            || !matches!(
                find_jit_forced_decorator(class, string_consts),
                Some((AngularDecoratorKind::Component | AngularDecoratorKind::Directive, _))
            )
        {
            continue;
        }
        for element in &class.body.body {
            let ClassElement::PropertyDefinition(prop) = element else { continue };
            // The keys `extract_all_jit_member_decorators` lowers.
            if !matches!(
                prop.key,
                PropertyKey::StaticIdentifier(_)
                    | PropertyKey::StaticStringLiteral(_)
                    | PropertyKey::StringLiteral(_)
            ) {
                continue;
            }
            let Some(Expression::CallExpression(call)) = &prop.value else { continue };
            let is_signal_input = crate::directive::initializer_api(
                &call.callee,
                Some(string_consts),
                &[crate::directive::INPUT_API],
            )
            .is_some();
            let has_input_decorator = prop.decorators.iter().any(|decorator| {
                crate::directive::angular_member_decorator(decorator, Some(string_consts))
                    == Some("Input")
            });
            if is_signal_input && !has_input_decorator {
                fields.insert(prop.span);
            }
        }
    }
    fields
}

/// Returns `true` when any field of any JIT class has a synthesized decorator
/// (signal API lowering) that references the `@angular/core` namespace. Used to
/// gate the emission of `import * as i0 from "@angular/core"`.
fn jit_classes_need_angular_core_namespace(
    jit_classes: &[JitClassInfo],
    core_namespace: &str,
) -> bool {
    let prefix = format!("{core_namespace}.");
    jit_classes.iter().any(|info| {
        info.member_decorators
            .iter()
            .any(|m| m.decorators.iter().any(|d| d.name.starts_with(&prefix)))
    })
}

/// Minimal JS-string escape for values embedded in synthesized propDecorator text.
/// Property names are TS identifiers or string literals, so only `\` and `"`
/// matter, and a stored lone surrogate is printed as its `\uXXXX` escape.
fn escape_js_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for piece in pieces(s) {
        match piece {
            Piece::Char('\\') => out.push_str("\\\\"),
            Piece::Char('"') => out.push_str("\\\""),
            Piece::Char(c) => out.push(c),
            Piece::Lone(unit) => {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\\u{unit:04X}"));
            }
        }
    }
    out
}

/// Build the propDecorators static property text for JIT member decorator metadata.
fn build_prop_decorators_text(members: &[JitMemberDecorator]) -> Option<String> {
    if members.is_empty() {
        return None;
    }

    let mut entries: std::vec::Vec<String> = std::vec::Vec::new();
    for member in members {
        let dec_strs: std::vec::Vec<String> = member
            .decorators
            .iter()
            .map(|d| {
                if let Some(ref args) = d.args {
                    format!("{{ type: {}, args: [{}] }}", d.name, args)
                } else {
                    format!("{{ type: {} }}", d.name)
                }
            })
            .collect();
        // String-literal member keys ('x-y') need quotes in the object literal.
        let key = if member.quoted_key {
            format!("\"{}\"", escape_js_string(&member.member_name))
        } else {
            member.member_name.clone()
        };
        entries.push(format!("    {}: [{}]", key, dec_strs.join(", ")));
    }

    Some(format!("static propDecorators = {{\n{}\n}}", entries.join(",\n")))
}

/// The JIT `type` of a constructor parameter's annotation, as ngtsc's
/// `typeReferenceToExpression` (downlevel_decorators_transform.ts) gives it:
/// a keyword or literal type is its runtime value (`String`, `Number`,
/// `Boolean`, `Object`), an array or tuple type is `Array`, a function or
/// constructor type is `Function`, a union is read after dropping only
/// `null`, and a type reference is its name unless it has no runtime value
/// (see [`type_ref_has_no_value`]), ignoring type arguments
/// (`Array<T>` → `Array`). Anything else is `undefined`: ngtsc writes `null`
/// only for a parameter with no annotation.
///
/// A name from a type-only import is erased, so it would throw a
/// `ReferenceError` when Angular reads `ctorParameters`. ngtsc follows the
/// import to the other file: an exported type is `undefined`, but a class
/// keeps its name. One file can't tell them apart, so it is always
/// `undefined` here.
///
/// With the file's `scoping` (whole-file JIT, which reaches nested classes),
/// the name is resolved like ngtsc's type checker does: a local class that
/// shadows the import keeps its name, and a local type alias, interface or
/// type parameter declared inside a function or block is `undefined`.
fn jit_param_type<'a>(
    type_annotation: &oxc_ast::ast::TSType<'a>,
    class: &oxc_ast::ast::Class<'a>,
    consts: &crate::directive::StringConsts<'_>,
    bindings: Option<&dyn FileBindings>,
) -> String {
    use oxc_ast::ast::{TSLiteral, TSType};
    let name = match type_annotation {
        TSType::TSFunctionType(_) | TSType::TSConstructorType(_) => "Function",
        TSType::TSArrayType(_) | TSType::TSTupleType(_) => "Array",
        TSType::TSBooleanKeyword(_) => "Boolean",
        TSType::TSStringKeyword(_) => "String",
        TSType::TSObjectKeyword(_) => "Object",
        TSType::TSNumberKeyword(_) => "Number",
        // `-1`, `1n` and `` `x` `` are other literal kinds in TypeScript.
        TSType::TSLiteralType(literal) => match &literal.literal {
            TSLiteral::BooleanLiteral(_) => "Boolean",
            TSLiteral::StringLiteral(_) => "String",
            TSLiteral::NumericLiteral(_) => "Number",
            _ => "undefined",
        },
        TSType::TSUnionType(union) => {
            let mut non_null =
                union.types.iter().filter(|t| !matches!(t, TSType::TSNullKeyword(_)));
            return match (non_null.next(), non_null.next()) {
                (Some(only), None) => jit_param_type(only, class, consts, bindings),
                _ => "undefined".to_string(),
            };
        }
        TSType::TSTypeReference(type_ref) => {
            let scoping = bindings.map(FileBindings::scoping);
            if type_ref_has_no_value(type_ref, class, consts, scoping) {
                "undefined"
            } else {
                return extract_ts_type_name_left(&type_ref.type_name);
            }
        }
        _ => "undefined",
    };
    name.to_string()
}

/// Whether ngtsc's `entityNameToExpression` finds no runtime value for a
/// parameter's type reference (`symbolIsRuntimeValue` is false): a class
/// type parameter, an interface or type alias, a `const enum`, or a name
/// from a type-only import.
///
/// The file's top-level declarations ([`crate::class_metadata::LocalDecls`])
/// only count when the name resolves to file scope: with the file's
/// `scoping` (whole-file JIT), a class nested in a function or block that
/// shadows a top-level interface keeps its name.
fn type_ref_has_no_value<'a>(
    type_ref: &oxc_ast::ast::TSTypeReference<'a>,
    class: &oxc_ast::ast::Class<'a>,
    consts: &crate::directive::StringConsts<'_>,
    scoping: Option<&oxc_semantic::Scoping>,
) -> bool {
    let Some(path) = crate::class_metadata::entity_path(&type_ref.type_name) else {
        return true;
    };
    let file_scope =
        scoping.is_none_or(|scoping| resolves_at_file_scope(scoping, &type_ref.type_name));
    path.len() == 1 && crate::class_metadata::type_param_names_of(class).contains(&path[0])
        || file_scope
            && consts.local_decls().is_some_and(|decls| {
                decls.is_type_only_token(&path, class) || decls.is_const_enum(&path)
            })
        // An import that the cross-file analysis followed to a `const enum`,
        // interface or type alias (only with `resolve_imported_values`).
        || file_scope
            && (consts.is_imported_const_enum(&path) || consts.is_imported_no_value(&path))
        || match scoping {
            Some(scoping) => resolves_to_no_value(scoping, &type_ref.type_name),
            None => consts.program().is_some_and(|program| is_type_only_import(program, &path[0])),
        }
        || names_lib_type(&type_ref.type_name, &path, consts, scoping)
}

/// Whether `name` (with its dotted `path`) is a global with no runtime value
/// (`Partial`, `Record`, `Intl.DateTimeFormatOptions`, `NodeJS.Timeout`, see
/// [`super::lib_type_names`]) that nothing in the file shadows. ngtsc's
/// checker finds no value for it, and the name would throw a
/// `ReferenceError`. A global a `declare global` block of the file gives a
/// value is left out. Any `globalThis.X` is `undefined` too: the transform
/// finds no declaration for `globalThis`.
fn names_lib_type(
    name: &oxc_ast::ast::TSTypeName<'_>,
    path: &[Ident<'_>],
    consts: &crate::directive::StringConsts<'_>,
    scoping: Option<&oxc_semantic::Scoping>,
) -> bool {
    let (Some(program), Some(decls)) = (consts.program(), consts.local_decls()) else {
        return false;
    };
    let path = path.iter().map(Ident::as_str).collect::<std::vec::Vec<_>>();
    let as_namespace = path.len() > 1;
    let unbound = match scoping {
        Some(scoping) => leading_identifier(name)
            .is_some_and(|id| !binds_with_meaning(scoping, id, as_namespace)),
        // Only top-level classes are read: the top-level bindings decide.
        None => !super::lib_type_names::binds_at_top_level(program, path[0], as_namespace),
    };
    unbound
        && (as_namespace && path[0] == "globalThis"
            || super::lib_type_names::is_unshadowed_lib_type(
                decls,
                &path,
                consts.iterator_has_value(),
            ))
}

/// Whether the DI token type `name` (with its dotted `path`) names a global
/// with no runtime value, resolved where it is written: ngtsc's NG2003
/// "This type does not have a value". Like [`names_lib_type`], except that
/// `globalThis.X` counts only when `X` is such a global (ngtsc 22.3.0 finds a
/// value for `globalThis.HTMLElement`).
pub(crate) fn names_lib_type_token(
    name: &oxc_ast::ast::TSTypeName<'_>,
    path: &[Ident<'_>],
    consts: &crate::directive::StringConsts<'_>,
    scoping: &oxc_semantic::Scoping,
) -> bool {
    let Some(decls) = consts.local_decls() else { return false };
    let path = path.iter().map(Ident::as_str).collect::<std::vec::Vec<_>>();
    // Whether `Iterator` has a value depends on the project's lib: unknown
    // when no tsconfig was read (`lib: ["esnext"]` gives it one).
    let global = match path.as_slice() {
        ["globalThis", rest @ ..] if !rest.is_empty() => rest,
        path => path,
    };
    if global.first() == Some(&"Iterator") && !consts.iterator_value_known() {
        return false;
    }
    // TypeScript 5.x (Angular 21 and older, maybe also used with 22) declares
    // `var Report` / `var ReportBody` in lib.dom, where 6.0 has interfaces
    // only. The TypeScript version is unknown here, so don't report them.
    if matches!(global, ["Report" | "ReportBody", ..]) {
        return false;
    }
    leading_identifier(name).is_some_and(|id| !binds_with_meaning(scoping, id, path.len() > 1))
        && super::lib_type_names::is_unshadowed_lib_type(decls, &path, consts.iterator_has_value())
}

/// Whether the first name of the type `name` (`ns` in `ns.Args`) resolves to
/// a binding inside a function, block, class or namespace (with a type
/// meaning, or a namespace meaning for a dotted name, as in
/// [`binds_with_meaning`]). The file's top-level declarations do not tell
/// what such a name is.
pub(crate) fn type_name_binds_nested(
    name: &oxc_ast::ast::TSTypeName<'_>,
    scoping: &oxc_semantic::Scoping,
) -> bool {
    let as_namespace = matches!(name, oxc_ast::ast::TSTypeName::QualifiedName(_));
    leading_identifier(name)
        .and_then(|id| binding_with_meaning(scoping, id, as_namespace))
        .is_some_and(|symbol| scoping.symbol_scope_id(symbol) != scoping.root_scope_id())
}

/// Whether `id`, the first name of a type reference, resolves in the file to
/// a binding with a type meaning, or a namespace meaning when
/// `as_namespace`. oxc binds a type reference to a same-named namespace or
/// merged function too; TypeScript skips those and looks further out.
fn binds_with_meaning(
    scoping: &oxc_semantic::Scoping,
    id: &oxc_ast::ast::IdentifierReference<'_>,
    as_namespace: bool,
) -> bool {
    binding_with_meaning(scoping, id, as_namespace).is_some()
}

/// The binding [`binds_with_meaning`] finds for `id`.
fn binding_with_meaning(
    scoping: &oxc_semantic::Scoping,
    id: &oxc_ast::ast::IdentifierReference<'_>,
    as_namespace: bool,
) -> Option<oxc_syntax::symbol::SymbolId> {
    use oxc_syntax::symbol::SymbolFlags;
    let mut symbol =
        id.reference_id.get().and_then(|reference| scoping.get_reference(reference).symbol_id())?;
    let meaning = SymbolFlags::Import
        | SymbolFlags::TypeImport
        | if as_namespace { SymbolFlags::Namespace } else { SymbolFlags::Type };
    loop {
        if scoping.symbol_flags(symbol).intersects(meaning) {
            return Some(symbol);
        }
        symbol = scoping
            .scope_parent_id(scoping.symbol_scope_id(symbol))
            .and_then(|scope| scoping.find_binding(scope, id.name))?;
    }
}

/// The leading name of `name` (`ns` in `ns.Args`), `None` for `this`.
fn leading_identifier<'b, 'a>(
    name: &'b oxc_ast::ast::TSTypeName<'a>,
) -> Option<&'b oxc_ast::ast::IdentifierReference<'a>> {
    match name {
        oxc_ast::ast::TSTypeName::IdentifierReference(id) => Some(id),
        oxc_ast::ast::TSTypeName::QualifiedName(qualified) => leading_identifier(&qualified.left),
        oxc_ast::ast::TSTypeName::ThisExpression(_) => None,
    }
}

/// Whether the leading name of `name` (`ns` in `ns.Args`) resolves to a
/// file-scope declaration, or to none in the file.
fn resolves_at_file_scope(
    scoping: &oxc_semantic::Scoping,
    name: &oxc_ast::ast::TSTypeName<'_>,
) -> bool {
    let mut name = name;
    let id = loop {
        match name {
            oxc_ast::ast::TSTypeName::IdentifierReference(id) => break id,
            oxc_ast::ast::TSTypeName::QualifiedName(qualified) => name = &qualified.left,
            oxc_ast::ast::TSTypeName::ThisExpression(_) => return false,
        }
    };
    id.reference_id
        .get()
        .and_then(|reference| scoping.get_reference(reference).symbol_id())
        .is_none_or(|symbol| scoping.symbol_scope_id(symbol) == scoping.root_scope_id())
}

/// Whether the leading name of `name` (`ns` in `ns.Args`) resolves to a
/// binding with no runtime value: a type-only import, or a type alias,
/// interface or type parameter declared inside a function or block. A
/// top-level declaration is left to [`crate::class_metadata::LocalDecls`],
/// which knows what it merges with.
fn resolves_to_no_value(
    scoping: &oxc_semantic::Scoping,
    name: &oxc_ast::ast::TSTypeName<'_>,
) -> bool {
    let mut name = name;
    let id = loop {
        match name {
            oxc_ast::ast::TSTypeName::IdentifierReference(id) => break id,
            oxc_ast::ast::TSTypeName::QualifiedName(qualified) => name = &qualified.left,
            oxc_ast::ast::TSTypeName::ThisExpression(_) => return false,
        }
    };
    let Some(symbol) =
        id.reference_id.get().and_then(|reference| scoping.get_reference(reference).symbol_id())
    else {
        return false;
    };
    let flags = scoping.symbol_flags(symbol);
    if flags.is_import() {
        return flags.is_type_import();
    }
    scoping.symbol_scope_id(symbol) != scoping.root_scope_id()
        && !flags.is_value()
        && (flags.is_type_alias() || flags.is_interface() || flags.is_type_parameter())
}

/// Whether `name` is bound by a type-only import: `import type { X }`,
/// `import { type X }`, `import type X` or `import type * as X`.
///
/// ngtsc's JIT transform looks through the import at the class and writes
/// `type: X` for it, but TypeScript drops the import: Angular gets a
/// `ReferenceError` when it reads the parameters. Oxc writes `undefined`, as
/// ngtsc does for a type without a value.
fn is_type_only_import(program: &oxc_ast::ast::Program<'_>, name: &str) -> bool {
    use oxc_ast::ast::ImportDeclarationSpecifier;
    program.body.iter().any(|stmt| {
        let Statement::ImportDeclaration(import) = stmt else { return false };
        import.specifiers.iter().flatten().any(|spec| match spec {
            ImportDeclarationSpecifier::ImportSpecifier(spec) => {
                spec.local.name == name
                    && (import.import_kind.is_type() || spec.import_kind.is_type())
            }
            ImportDeclarationSpecifier::ImportDefaultSpecifier(spec) => {
                spec.local.name == name && import.import_kind.is_type()
            }
            ImportDeclarationSpecifier::ImportNamespaceSpecifier(spec) => {
                spec.local.name == name && import.import_kind.is_type()
            }
        })
    })
}

/// Helper to extract the string from a TSTypeName (left side of qualified name).
fn extract_ts_type_name_left(name: &oxc_ast::ast::TSTypeName<'_>) -> String {
    match name {
        oxc_ast::ast::TSTypeName::IdentifierReference(id) => id.name.to_string(),
        oxc_ast::ast::TSTypeName::QualifiedName(qn) => {
            format!("{}.{}", extract_ts_type_name_left(&qn.left), qn.right.name)
        }
        _ => String::new(),
    }
}

/// Build the ctorParameters static property text.
///
/// `None` params (no constructor implementation, or one ngtsc's downlevel
/// decorator transform skips, see [`collect_jit_class_info`]) give no
/// property. An explicit constructor without parameters gives `() => []`, like
/// ngtsc: for an Angular-decorated class it emits `ctorParameters` for any
/// constructor with a body.
fn build_ctor_parameters_text(params: Option<&[JitCtorParam]>) -> Option<String> {
    let params = params?;
    if params.is_empty() {
        return Some("static ctorParameters = () => []".to_string());
    }

    let mut entries = std::vec::Vec::new();
    for param in params {
        // ngtsc emits bare `null` for a param with neither type nor
        // decorators (downlevel_decorators_transform.ts).
        if param.type_name.is_none() && param.decorators.is_empty() {
            entries.push("null".to_string());
            continue;
        }
        let mut parts = std::vec::Vec::new();

        // type
        if let Some(ref type_name) = param.type_name {
            parts.push(format!("type: {}", type_name));
        } else {
            parts.push("type: undefined".to_string());
        }

        // decorators
        if !param.decorators.is_empty() {
            let dec_strs: std::vec::Vec<String> = param
                .decorators
                .iter()
                .map(|d| {
                    if let Some(ref args) = d.args {
                        format!("{{ type: {}, args: [{}] }}", d.name, args)
                    } else {
                        format!("{{ type: {} }}", d.name)
                    }
                })
                .collect();
            parts.push(format!("decorators: [{}]", dec_strs.join(", ")));
        }

        entries.push(format!("{{ {} }}", parts.join(", ")));
    }

    Some(format!("static ctorParameters = () => [\n    {}\n]", entries.join(",\n    ")))
}

/// Build the modified decorator expression text for JIT __decorate call.
///
/// For @Component decorators, replaces, like the Angular CLI's JIT resource transformer:
/// - `templateUrl: './path'` → `template: __NG_CLI_RESOURCE__N`
/// - `styles`, `styleUrl` and `styleUrls` → one `styles: [__NG_CLI_RESOURCE__N, ...]` at the end,
///   the inline styles first. Each string is an import, so that a build tool can preprocess it;
///   other elements stay as written. Without any style there is no `styles`, which would win over
///   the one of a spread.
///
/// `consts` and `allocator` enable folding the same identifier and template-
/// literal interpolation shapes as the AOT metadata extraction path (e.g.
/// `` templateUrl: `${DIR}/x.html` `` with a same-file `const DIR = '...'`).
fn build_jit_decorator_text<'a>(
    allocator: &'a Allocator,
    source: &str,
    decorator: &'a oxc_ast::ast::Decorator<'a>,
    decorator_kind: AngularDecoratorKind,
    resource_counter: &mut u32,
    resource_imports: &mut std::vec::Vec<(String, String)>, // (import_name, specifier)
    consts: &crate::directive::StringConsts<'a>,
    scope: JitDecoratorScope<'_>,
) -> String {
    // A URL that reads a binding of an enclosing function or block stays as
    // written, like any URL the folding can't read (see
    // [`JitDecoratorScope::reads_enclosing_binding`]).
    let resolve = |expr: &'a Expression<'a>| {
        if scope.reads_enclosing_binding(expr) {
            None
        } else {
            crate::directive::evaluate_string_value(allocator, expr, consts)
        }
    };
    let expr_start = decorator.expression.span().start as usize;
    let expr_end = decorator.expression.span().end as usize;
    let expr_text = &source[expr_start..expr_end];
    // The signal `debugName`s inside the expression, which it keeps.
    let mut edits: std::vec::Vec<(usize, usize, String)> =
        signal_debug_name::source_edits(source, decorator.expression.span())
            .into_iter()
            .map(|edit| (edit.start as usize, edit.end as usize, edit.replacement))
            .collect();

    // For non-Component decorators, just return the expression text as-is
    if !matches!(decorator_kind, AngularDecoratorKind::Component) {
        return apply_jit_decorator_text_edits(expr_text, edits);
    }

    // For Component decorators, check for resource properties to replace
    let Some(config_obj) = crate::directive::class_decorator_config(decorator) else {
        return apply_jit_decorator_text_edits(expr_text, edits);
    };

    // Collect the resource edits within the expression text
    let mut import_resource = |specifier: String| {
        let import_name = format!("__NG_CLI_RESOURCE__{}", *resource_counter);
        *resource_counter += 1;
        resource_imports.push((import_name.clone(), specifier));
        import_name
    };
    let as_written = |element: &oxc_ast::ast::ArrayExpressionElement<'a>| {
        signal_debug_name::source_text(source, element.span()).into_owned()
    };
    let mut inline_styles = std::vec::Vec::new();
    let mut external_styles = std::vec::Vec::new();
    // Indices of the properties that go into the one `styles`
    let mut style_properties = std::vec::Vec::new();
    for (index, prop) in config_obj.properties.iter().enumerate() {
        if let ObjectPropertyKind::ObjectProperty(prop) = prop {
            let key_name = match &prop.key {
                PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
                PropertyKey::StaticStringLiteral(s) | PropertyKey::StringLiteral(s) => {
                    s.value.as_str()
                }
                _ => None,
            };

            match key_name {
                Some("templateUrl") => {
                    // Resolve the URL the way AOT extraction reads it (the
                    // const folder, then the partial evaluator) so JIT and AOT
                    // accept the same metadata shapes.
                    if let Some(url) = resolve(&prop.value).filter(|url| !url.is_empty()) {
                        let import_name =
                            import_resource(format!("angular:jit:template:file;{}", url.as_str()));

                        // Replace the entire property: `templateUrl: './app.html'` → `template: __NG_CLI_RESOURCE__0`
                        let prop_start = prop.span.start as usize - expr_start;
                        let prop_end = prop.span.end as usize - expr_start;
                        edits.push((prop_start, prop_end, format!("template: {}", import_name)));
                    }
                }
                Some("styles") => {
                    if let Some(css) = string_literal_value(&prop.value) {
                        inline_styles.push(import_resource(jit_inline_style(css)));
                        style_properties.push(index);
                    } else if let Expression::ArrayExpression(arr) = &prop.value {
                        for elem in &arr.elements {
                            match elem.as_expression().and_then(string_literal_value) {
                                // Like no style at all
                                Some("") => {}
                                Some(css) => {
                                    inline_styles.push(import_resource(jit_inline_style(css)));
                                }
                                None => inline_styles.push(as_written(elem)),
                            }
                        }
                        style_properties.push(index);
                    }
                }
                Some("styleUrl") => {
                    // Single style URL
                    if let Some(url) = resolve(&prop.value) {
                        external_styles.push(import_resource(format!(
                            "angular:jit:style:file;{}",
                            url.as_str()
                        )));
                        style_properties.push(index);
                    }
                }
                Some("styleUrls") => {
                    // Array of style URLs — fold each element through the same
                    // resolver so `${DIR}/a.css`-style entries are accepted.
                    if let Expression::ArrayExpression(arr) = &prop.value {
                        for elem in &arr.elements {
                            match elem.as_expression().and_then(resolve) {
                                Some(url) if url.is_empty() => {}
                                Some(url) => external_styles.push(import_resource(format!(
                                    "angular:jit:style:file;{}",
                                    url.as_str()
                                ))),
                                None => external_styles.push(as_written(elem)),
                            }
                        }
                        style_properties.push(index);
                    }
                }
                _ => {}
            }
        }
    }

    // Leave out the style properties, and end the object with the one `styles`. At the end it
    // also wins over the `styles` of a spread, as in the CLI's output.
    if !style_properties.is_empty() {
        inline_styles.append(&mut external_styles);
        let last = config_obj.properties.len() - 1;
        let start_of = |index: usize| config_obj.properties[index].span().start as usize;
        // A signal `debugName` edit inside a property that goes would edit what is not there.
        for &index in &style_properties {
            let span = config_obj.properties[index].span();
            let range = span.start as usize - expr_start..span.end as usize - expr_start;
            edits.retain(|(start, ..)| !range.contains(start));
            if index != last {
                edits.push((range.start, start_of(index + 1) - expr_start, String::new()));
            }
        }
        let styles = format!("styles: [{}]", inline_styles.join(", "));
        let last_end = config_obj.properties[last].span().end as usize - expr_start;
        let has_styles = !inline_styles.is_empty();
        if style_properties.last() != Some(&last) {
            if has_styles {
                edits.push((last_end, last_end, format!(", {styles}")));
            }
        } else if has_styles {
            edits.push((start_of(last) - expr_start, last_end, styles));
        } else {
            // With the comma before it, as there can be one after it.
            let kept = (0..last).rfind(|index| !style_properties.contains(index));
            let (start, end) = match kept {
                Some(kept) => {
                    (config_obj.properties[kept].span().end as usize - expr_start, last_end)
                }
                None => {
                    let object = config_obj.span.shrink(1);
                    (object.start as usize - expr_start, object.end as usize - expr_start)
                }
            };
            edits.retain(|(edit_start, ..)| !(start..end).contains(edit_start));
            edits.push((start, end, String::new()));
        }
    }

    apply_jit_decorator_text_edits(expr_text, edits)
}

/// The text of a string literal or a template literal without expressions, TypeScript's
/// `isStringLiteralLike`.
fn string_literal_value<'a>(expression: &'a Expression<'a>) -> Option<&'a str> {
    match expression {
        Expression::StringLiteral(literal) => literal.value.as_str(),
        Expression::TemplateLiteral(literal) if literal.expressions.is_empty() => {
            literal.quasis.first()?.value.cooked?.as_str()
        }
        _ => None,
    }
}

/// The CLI's `generateJitInlineUri`: the CSS in base64, so that it is one specifier.
fn jit_inline_style(css: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut specifier = String::from("angular:jit:style:inline;");
    specifier.reserve(css.len().div_ceil(3) * 4);
    for chunk in css.as_bytes().chunks(3) {
        let bits = chunk.iter().fold(0u32, |bits, byte| bits << 8 | u32::from(*byte))
            << (8 * (3 - chunk.len()));
        for index in 0..4 {
            specifier.push(if index <= chunk.len() {
                ALPHABET[(bits >> (18 - 6 * index) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    specifier
}

/// The import line for a JIT resource (`angular:jit:template:file;./a.html`).
/// The Angular CLI builds the specifier with `factory.createStringLiteral`, so
/// the TypeScript printer escapes text outside ASCII (`./t\u00E9.html`).
fn jit_resource_import(import_name: &str, specifier: &str) -> String {
    format!(
        "import {import_name} from {};\n",
        crate::output::emitter::escape_string(specifier, false)
    )
}

/// `text` with `edits` (offsets into it) applied.
fn apply_jit_decorator_text_edits(
    text: &str,
    mut edits: std::vec::Vec<(usize, usize, String)>,
) -> String {
    // Apply edits in reverse order to preserve positions
    let mut result = text.to_string();
    edits.sort_by(|a, b| b.0.cmp(&a.0));
    for (start, end, replacement) in edits {
        result.replace_range(start..end, &replacement);
    }

    result
}

/// The TypeScript options that change JIT output.
struct JitCompilerOptions {
    /// [`TransformOptions::use_define_for_class_fields`].
    use_define: bool,
    /// Whether the imports without a value use stay.
    verbatim_module_syntax: bool,
}

/// Transform an Angular TypeScript file in JIT (Just-In-Time) compilation mode.
///
/// Strip TypeScript syntax from JIT output using oxc_transformer.
///
/// This runs as a post-pass after JIT text-edits, converting TypeScript → JavaScript.
/// It handles abstract members, type annotations, parameter properties, etc.
///
/// With `sourcemap`, also returns the printer's map from the output back
/// to `code`. Returns no map when `code` is returned as is.
///
/// `namespace_param_placeholder` names the namespace exports that go through
/// the parameter of the namespace's function (see [`namespace_name_is_shadowed`]):
/// each one is renamed to that parameter once the namespace is lowered.
///
/// Without `use_define`, class fields become assignments (see
/// [`TransformOptions::use_define_for_class_fields`]).
///
/// `is_valueless` tells whether the other file of an import without a use as a value shows none for
/// it. `imports_in_dropped_decorators` are imports with such a use that `code` no longer has.
///
/// `diagnostics` takes what the transformer can't compile (`export let` in a
/// `namespace`), at its place in `code`. Its output is wrong then.
#[allow(clippy::too_many_arguments)]
fn strip_typescript<'a>(
    allocator: &'a Allocator,
    path: &str,
    code: &'a str,
    sourcemap: bool,
    namespace_param_placeholder: Option<&str>,
    imported_enum_reads: Option<&super::ambient_enum_reads::ImportedEnumReads>,
    is_valueless: impl Fn(&str) -> bool,
    imports_in_dropped_decorators: &FxHashSet<Ident<'_>>,
    compiler_options: &JitCompilerOptions,
    diagnostics: &mut std::vec::Vec<OxcDiagnostic>,
) -> (String, Option<SourceMap<'a>>) {
    let JitCompilerOptions { use_define, verbatim_module_syntax } = *compiler_options;
    let source_type = SourceType::from_path(path).unwrap_or_default();
    let parser_ret = Parser::new(allocator, code, source_type).parse();
    if parser_ret.fatal_error {
        return (code.to_string(), None);
    }

    let mut program = parser_ret.program;

    // An import whose specifiers all carry inline `type` modifiers has no runtime
    // bindings. Promote it to `import type` so the transformer elides the whole
    // statement instead of leaving a bare side-effect import behind.
    // This intentionally diverges from tsc's verbatimModuleSyntax (which keeps
    // `import {}` for side effects) to match Angular CLI's esbuild pipeline;
    // side effects need an explicit `import 'mod'`, which is left untouched.
    // `import {} from 'mod'` goes too, unless `verbatimModuleSyntax` keeps it.
    for stmt in &mut program.body {
        if let Statement::ImportDeclaration(import_decl) = stmt
            && import_decl.import_kind == ImportOrExportKind::Value
            && import_decl.specifiers.as_ref().is_some_and(|specs| {
                !(specs.is_empty() && verbatim_module_syntax)
                    && specs.iter().all(|spec| {
                        matches!(
                            spec,
                            ImportDeclarationSpecifier::ImportSpecifier(s)
                                if s.import_kind.is_type()
                        )
                    })
            })
        {
            import_decl.import_kind = ImportOrExportKind::Type;
        }
    }

    // A `declare const enum` has no runtime object, so TypeScript inlines its
    // member reads (`E.A` -> `1`). Only those are inlined here: a const enum
    // with a body keeps its object and its reads, as under `isolatedModules`.
    // Marking those as plain enums limits `optimize_const_enums` to the
    // ambient ones.
    // A `const enum` in a `declare namespace`, `declare global` or
    // `declare module` block is ambient too.
    struct KeepConstEnumObjects {
        ambient: u32,
        /// Whether a member of a type, or of a class, has a computed key.
        has_type_keys: bool,
        has_tags: bool,
    }
    impl<'a> oxc_ast_visit::VisitMut<'a> for KeepConstEnumObjects {
        fn visit_ts_enum_declaration(&mut self, it: &mut oxc_ast::ast::TSEnumDeclaration<'a>) {
            if !it.declare && self.ambient == 0 {
                it.r#const = false;
            }
            oxc_ast_visit::walk_mut::walk_ts_enum_declaration(self, it);
        }

        fn visit_ts_namespace_declaration(
            &mut self,
            it: &mut oxc_ast::ast::TSNamespaceDeclaration<'a>,
        ) {
            self.ambient += u32::from(it.declare);
            oxc_ast_visit::walk_mut::walk_ts_namespace_declaration(self, it);
            self.ambient -= u32::from(it.declare);
        }

        fn visit_ts_global_declaration(&mut self, it: &mut oxc_ast::ast::TSGlobalDeclaration<'a>) {
            self.ambient += 1;
            oxc_ast_visit::walk_mut::walk_ts_global_declaration(self, it);
            self.ambient -= 1;
        }

        fn visit_ts_external_module_declaration(
            &mut self,
            it: &mut oxc_ast::ast::TSExternalModuleDeclaration<'a>,
        ) {
            self.ambient += 1;
            oxc_ast_visit::walk_mut::walk_ts_external_module_declaration(self, it);
            self.ambient -= 1;
        }

        fn visit_ts_property_signature(&mut self, it: &mut oxc_ast::ast::TSPropertySignature<'a>) {
            self.has_type_keys |= it.key.is_computed();
            oxc_ast_visit::walk_mut::walk_ts_property_signature(self, it);
        }

        fn visit_ts_method_signature(&mut self, it: &mut oxc_ast::ast::TSMethodSignature<'a>) {
            self.has_type_keys |= it.key.is_computed();
            oxc_ast_visit::walk_mut::walk_ts_method_signature(self, it);
        }

        fn visit_class_element(&mut self, it: &mut oxc_ast::ast::ClassElement<'a>) {
            self.has_type_keys |= it.computed();
            oxc_ast_visit::walk_mut::walk_class_element(self, it);
        }

        fn visit_tagged_template_expression(
            &mut self,
            it: &mut oxc_ast::ast::TaggedTemplateExpression<'a>,
        ) {
            self.has_tags = true;
            oxc_ast_visit::walk_mut::walk_tagged_template_expression(self, it);
        }
    }
    let mut enums = KeepConstEnumObjects { ambient: 0, has_type_keys: false, has_tags: false };
    oxc_ast_visit::VisitMut::visit_program(&mut enums, &mut program);
    let KeepConstEnumObjects { has_type_keys, has_tags, .. } = enums;

    if !use_define {
        let ast = oxc_ast::builder::AstBuilder::from_program(allocator, &program);
        super::inherited_constructor::add_inherited_constructors(&mut program, ast);
    }

    // The transformer's enum lowering reads the member values that
    // `with_enum_eval` computes; without them it panics on any `enum`.
    let build_scoping = |program: &Program<'_>| {
        oxc_semantic::SemanticBuilder::new()
            .with_excess_capacity(2.0)
            .with_enum_eval(true)
            .build(program)
            .semantic
            .into_scoping()
    };
    let mut scoping = build_scoping(&program);

    // Rewrite the const enum reads TypeScript inlines but the transformer
    // skips. A rewritten initializer can now be evaluated, so build the
    // member values again.
    let mut reads = ConstEnumReads {
        scoping: &scoping,
        ast: oxc_ast::builder::AstBuilder::from_program(allocator, &program),
        ambient: 0,
        changed: false,
    };
    oxc_ast_visit::VisitMut::visit_program(&mut reads, &mut program);
    if reads.changed {
        scoping = build_scoping(&program);
    }

    // The ambient `const enum` reads the transformer skips: `NS.E.K`, a
    // `declare global` one, and other files' (see `ambient_enum_reads`).
    let mut ambient_reads = super::ambient_enum_reads::InlineAmbientEnumReads::new(
        &program,
        &scoping,
        oxc_ast::builder::AstBuilder::from_program(allocator, &program),
        imported_enum_reads,
    );
    let has_dropped_exports =
        imported_enum_reads.is_some_and(|reads| !reads.dropped_exports.is_empty());
    if !ambient_reads.is_empty() || has_dropped_exports {
        oxc_ast_visit::VisitMut::visit_program(&mut ambient_reads, &mut program);
        ambient_reads.drop_exports(&mut program);
        ambient_reads.drop_aliases(&mut program);
        scoping = build_scoping(&program);
    }

    let ast = oxc_ast::builder::AstBuilder::from_program(allocator, &program);
    if super::merged_namespaces::read_through_namespaces(&mut program, &scoping, ast) {
        scoping = build_scoping(&program);
    }

    // The transformer drops an import that only the computed key of a type names, or only a
    // dropped decorator. TypeScript, for which that is a use as a value, keeps it. The transformer
    // takes back the uses inside what it removes, so the import gets one of its own.
    let type_keys =
        has_type_keys.then(|| super::type_keys::imports_in_type_keys(&program, &scoping));
    let keys = type_keys.into_iter().flatten().filter(|(_, key)| key.is_value);
    for name in keys.map(|(name, _)| name).chain(imports_in_dropped_decorators.iter().copied()) {
        if let Some(symbol) = scoping.get_root_binding(name)
            && !is_valueless(name.as_str())
        {
            let reference =
                scoping.create_reference(oxc_syntax::reference::Reference::new_with_symbol_id(
                    scoping.symbol_declaration(symbol),
                    symbol,
                    scoping.root_scope_id(),
                    oxc_syntax::reference::ReferenceFlags::Read,
                ));
            scoping.add_resolved_reference(symbol, reference);
        }
    }

    let ts_options = oxc_transformer::TypeScriptOptions {
        only_remove_type_imports: verbatim_module_syntax,
        optimize_const_enums: true,
        remove_class_fields_without_initializer: !use_define,
        ..Default::default()
    };

    // This alone moves the fields into the constructor, and the static ones
    // into static blocks, as `tsc` does: the class properties plugin would
    // lower `#private` members too.
    let assumptions = oxc_transformer::CompilerAssumptions {
        set_public_class_fields: !use_define,
        ..Default::default()
    };
    // Auto-accessors take part in the order of the initializers. The legacy
    // decorators transform lowers them as `tsc` does; without it they stay, and
    // so do the fields before them. No decorator is left to lower.
    let decorator = oxc_transformer::DecoratorOptions { legacy: !use_define, ..Default::default() };
    let transform_options = oxc_transformer::TransformOptions {
        typescript: ts_options,
        assumptions,
        decorator,
        ..Default::default()
    };

    let transformer =
        oxc_transformer::Transformer::new(allocator, Path::new(path), &transform_options);
    diagnostics.extend(transformer.build_with_scoping(scoping, &mut program).diagnostics);

    if let Some(placeholder) = namespace_param_placeholder {
        let mut renamer = NamespaceParamRenamer { placeholder, params: std::vec::Vec::new() };
        oxc_ast_visit::VisitMut::visit_program(&mut renamer, &mut program);
    }

    let map_path = sourcemap.then(|| std::path::PathBuf::from(path));
    let codegen_ret = print_program(allocator, &mut program, code, map_path, has_tags);

    (codegen_ret.code, codegen_ret.map)
}

/// Rewrites reads of a `declare const enum` that TypeScript inlines but
/// oxc's inliner skips, which needs a bare name and a string key:
/// - `E[`A`]` -> `E["A"]`.
/// - `(E).A`, `E!.A`, `(E satisfies T).A`, `(E as typeof E).A` -> `E.A`.
///   TypeScript does not evaluate these in a member initializer, so they are
///   kept in an ambient enum, whose initializers are only evaluated.
/// - `E?.A` -> `E.A` in an ambient enum's initializer, which TypeScript
///   evaluates and oxc's evaluator does not. Elsewhere the inliner takes it.
struct ConstEnumReads<'s, 'a> {
    scoping: &'s oxc_semantic::Scoping,
    ast: oxc_ast::builder::AstBuilder<'a>,
    /// Depth of `declare` enums and namespaces around the visited node.
    ambient: u32,
    changed: bool,
}

impl<'a> ConstEnumReads<'_, 'a> {
    fn const_enum_symbol(
        &self,
        ident: &oxc_ast::ast::IdentifierReference<'a>,
    ) -> Option<oxc_semantic::SymbolId> {
        let symbol = self.scoping.get_reference(ident.reference_id.get()?).symbol_id()?;
        self.scoping.is_const_enum(symbol).then_some(symbol)
    }

    /// Whether `object` is a const enum name inside parens, `!`, `satisfies`
    /// or casts to `typeof` that name.
    fn is_wrapped_const_enum(&self, object: &Expression<'a>) -> bool {
        use oxc_ast::ast::{TSType, TSTypeQueryExprName};
        let mut casts = std::vec::Vec::new();
        let mut inner = object;
        loop {
            inner = match inner {
                Expression::ParenthesizedExpression(e) => &e.expression,
                Expression::TSNonNullExpression(e) => &e.expression,
                Expression::TSSatisfiesExpression(e) => &e.expression,
                Expression::TSAsExpression(e) => {
                    casts.push(&e.type_annotation);
                    &e.expression
                }
                Expression::TSTypeAssertion(e) => {
                    casts.push(&e.type_annotation);
                    &e.expression
                }
                _ => break,
            };
        }
        let Expression::Identifier(ident) = inner else { return false };
        if std::ptr::eq(inner, object) {
            return false;
        }
        let Some(symbol) = self.const_enum_symbol(ident) else { return false };
        casts.iter().all(|ty| match ty {
            TSType::TSTypeQuery(query) => {
                query.type_arguments.is_none()
                    && matches!(&query.expr_name, TSTypeQueryExprName::IdentifierReference(name)
                        if name.reference_id.get().and_then(|id| self.scoping.get_reference(id).symbol_id())
                            == Some(symbol))
            }
            _ => false,
        })
    }

    fn unwrap_object(&mut self, object: &mut Expression<'a>) {
        if self.ambient > 0 || !self.is_wrapped_const_enum(object) {
            return;
        }
        let mut expr = object.take_in(&self.ast);
        *object = loop {
            expr = match expr {
                Expression::ParenthesizedExpression(e) => e.unbox().expression,
                Expression::TSNonNullExpression(e) => e.unbox().expression,
                Expression::TSSatisfiesExpression(e) => e.unbox().expression,
                Expression::TSAsExpression(e) => e.unbox().expression,
                Expression::TSTypeAssertion(e) => e.unbox().expression,
                name => break name,
            };
        };
        self.changed = true;
    }

    fn is_const_enum_name(&self, object: &Expression<'a>) -> bool {
        matches!(object, Expression::Identifier(ident) if self.const_enum_symbol(ident).is_some())
    }
}

impl<'a> oxc_ast_visit::VisitMut<'a> for ConstEnumReads<'_, 'a> {
    fn visit_ts_enum_declaration(&mut self, it: &mut oxc_ast::ast::TSEnumDeclaration<'a>) {
        self.ambient += u32::from(it.declare);
        oxc_ast_visit::walk_mut::walk_ts_enum_declaration(self, it);
        self.ambient -= u32::from(it.declare);
    }

    fn visit_ts_namespace_declaration(
        &mut self,
        it: &mut oxc_ast::ast::TSNamespaceDeclaration<'a>,
    ) {
        self.ambient += u32::from(it.declare);
        oxc_ast_visit::walk_mut::walk_ts_namespace_declaration(self, it);
        self.ambient -= u32::from(it.declare);
    }

    fn visit_ts_external_module_declaration(
        &mut self,
        it: &mut oxc_ast::ast::TSExternalModuleDeclaration<'a>,
    ) {
        self.ambient += 1;
        oxc_ast_visit::walk_mut::walk_ts_external_module_declaration(self, it);
        self.ambient -= 1;
    }

    fn visit_ts_global_declaration(&mut self, it: &mut oxc_ast::ast::TSGlobalDeclaration<'a>) {
        self.ambient += 1;
        oxc_ast_visit::walk_mut::walk_ts_global_declaration(self, it);
        self.ambient -= 1;
    }

    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        oxc_ast_visit::walk_mut::walk_expression(self, it);
        if self.ambient == 0 {
            return;
        }
        let Expression::ChainExpression(chain) = it else { return };
        let is_optional_read = match &chain.expression {
            oxc_ast::ast::ChainElement::StaticMemberExpression(member) => {
                member.optional && self.is_const_enum_name(&member.object)
            }
            oxc_ast::ast::ChainElement::ComputedMemberExpression(member) => {
                member.optional && self.is_const_enum_name(&member.object)
            }
            _ => false,
        };
        if !is_optional_read {
            return;
        }
        let Expression::ChainExpression(chain) = it.take_in(&self.ast) else { unreachable!() };
        *it = match chain.unbox().expression {
            oxc_ast::ast::ChainElement::StaticMemberExpression(mut member) => {
                member.optional = false;
                Expression::StaticMemberExpression(member)
            }
            oxc_ast::ast::ChainElement::ComputedMemberExpression(mut member) => {
                member.optional = false;
                Expression::ComputedMemberExpression(member)
            }
            _ => unreachable!(),
        };
        self.changed = true;
    }

    fn visit_static_member_expression(
        &mut self,
        it: &mut oxc_ast::ast::StaticMemberExpression<'a>,
    ) {
        oxc_ast_visit::walk_mut::walk_static_member_expression(self, it);
        self.unwrap_object(&mut it.object);
    }

    fn visit_computed_member_expression(
        &mut self,
        it: &mut oxc_ast::ast::ComputedMemberExpression<'a>,
    ) {
        oxc_ast_visit::walk_mut::walk_computed_member_expression(self, it);
        self.unwrap_object(&mut it.object);
        if !self.is_const_enum_name(&it.object) {
            return;
        }
        let Expression::TemplateLiteral(template) = &it.expression else { return };
        if !template.expressions.is_empty() {
            return;
        }
        let Some(value) = template.quasis.first().and_then(|quasi| quasi.value.cooked) else {
            return;
        };
        it.expression = Expression::new_string_literal(template.span, value, None, &self.ast);
        self.changed = true;
    }
}

/// Renames each read of `placeholder` to the first parameter of the function
/// around it. A placeholder only stands at a namespace body's top level, so
/// that function is the namespace's, and its parameter is the namespace object.
struct NamespaceParamRenamer<'p, 'a> {
    placeholder: &'p str,
    params: std::vec::Vec<Option<Ident<'a>>>,
}

impl<'a> oxc_ast_visit::VisitMut<'a> for NamespaceParamRenamer<'_, 'a> {
    fn visit_function(
        &mut self,
        it: &mut oxc_ast::ast::Function<'a>,
        flags: oxc_semantic::ScopeFlags,
    ) {
        let param = it.params.items.first().and_then(|p| p.pattern.get_binding_identifier());
        self.params.push(param.map(|id| id.name));
        oxc_ast_visit::walk_mut::walk_function(self, it, flags);
        self.params.pop();
    }

    fn visit_identifier_reference(&mut self, it: &mut oxc_ast::ast::IdentifierReference<'a>) {
        if it.name == self.placeholder
            && let Some(Some(param)) = self.params.last()
        {
            it.name = *param;
        }
    }
}

/// Whether the namespace's name, read at the top level of its body, names
/// something other than the namespace once TypeScript is stripped: a value of
/// that name declared in the body (`namespace N { const N = 1; }`), or in an
/// outer namespace's body for a nested one. A type, or an ambient
/// declaration, leaves no binding behind. Flags of merged declarations are
/// unioned, so each declaration is checked on its own: `declare namespace N`
/// next to `class N` still leaves the class.
fn namespace_name_is_shadowed(
    scoping: &oxc_semantic::Scoping,
    namespace: &oxc_ast::ast::TSNamespaceDeclaration<'_>,
) -> bool {
    use oxc_semantic::SymbolFlags;
    let Some(symbol) = namespace
        .scope_id
        .get()
        .and_then(|scope_id| scoping.find_binding(scope_id, namespace.id.name))
    else {
        return false;
    };
    let is_runtime = |flags: SymbolFlags| {
        !flags.contains(SymbolFlags::Ambient)
            && flags.intersects(SymbolFlags::Value | SymbolFlags::Import)
    };
    let declarations = scoping.symbol_redeclarations(symbol);
    Some(symbol) != namespace.id.symbol_id.get()
        && if declarations.is_empty() {
            is_runtime(scoping.symbol_flags(symbol))
        } else {
            declarations.iter().any(|declaration| is_runtime(declaration.flags))
        }
}

/// `base`, or `base` with a number, that `source` doesn't contain: for a
/// placeholder in the JIT output.
fn jit_placeholder_name(source: &str, base: &str) -> String {
    (0u32..)
        .map(|n| if n == 0 { base.to_string() } else { format!("{base}_{n}") })
        .find(|name| !source.contains(name.as_str()))
        .expect("a free name")
}

/// Where the declarations of the JIT helpers go: a short statement that takes
/// their place until the code is printed. They are the same in every file, so
/// they are not parsed, transformed and printed with each.
struct JitHelpersPlaceholder {
    /// `var __ngHelpers;`, with a name that is nowhere in the source.
    statement: String,
    declarations: String,
}

impl JitHelpersPlaceholder {
    fn new(source: &str, declarations: String) -> Self {
        let name = jit_placeholder_name(source, "__ngHelpers");
        Self { statement: format!("var {name};"), declarations }
    }

    /// Put the declarations in the place of the statement in `code`, and move
    /// the lines below it in `map`, the source map of `code`. The declarations
    /// come from no place in the source.
    #[expect(clippy::cast_possible_truncation, reason = "a source is under 4 GiB")]
    fn replace(&self, code: &mut String, map: Option<&mut SourceMap<'_>>) {
        let Some(start) = code.find(&self.statement) else { return };
        if let Some(map) = map {
            let line = crate::util::line_and_column(code, start as u32).0 as u32 - 1;
            let added = self.declarations.matches('\n').count() as u32;
            let mut parts = std::mem::take(map).into_parts();
            for token in &mut parts.tokens {
                *token = match token.get_dst_line().cmp(&line) {
                    std::cmp::Ordering::Less => continue,
                    std::cmp::Ordering::Equal => Token::unmapped(line, token.get_dst_col()),
                    std::cmp::Ordering::Greater => Token::new(
                        token.get_dst_line() + added,
                        token.get_dst_col(),
                        token.get_src_line(),
                        token.get_src_col(),
                        token.get_source_id(),
                        token.get_name_id(),
                    ),
                };
            }
            *map = SourceMap::from_parts(parts);
        }
        code.replace_range(start..start + self.statement.len(), &self.declarations);
    }
}

/// TypeScript's `__decorate`, without `importHelpers`.
const DECORATE_HELPER: &str = r#" || function (decorators, target, key, desc) {
    var c = arguments.length, r = c < 3 ? target : desc === null ? desc = Object.getOwnPropertyDescriptor(target, key) : desc, d;
    if (typeof Reflect === "object" && typeof Reflect.decorate === "function") r = Reflect.decorate(decorators, target, key, desc);
    else for (var i = decorators.length - 1; i >= 0; i--) if (d = decorators[i]) r = (c < 3 ? d(r) : c > 3 ? d(target, key, r) : d(target, key)) || r;
    return c > 3 && r && Object.defineProperty(target, key, r), r;
};
"#;

/// TypeScript's `__param`, without `importHelpers`.
const PARAM_HELPER: &str = " || function (paramIndex, decorator) {
    return function (target, key) { decorator(target, key, paramIndex); }
};
";

/// TypeScript's `__metadata`, without `importHelpers`.
const METADATA_HELPER: &str = r#" || function (k, v) {
    if (typeof Reflect === "object" && typeof Reflect.metadata === "function") return Reflect.metadata(k, v);
};
"#;

/// The local names the lowered classes call TypeScript's `__decorate`,
/// `__param` and `__metadata` by. TypeScript's `importHelpers` imports a helper under a unique
/// name: the helper's own name unless an identifier of the file has that text
/// (a binding, a reference, a property or type name, anywhere in the file),
/// else the first free `__decorate_1`, `__decorate_2`, ... A string or comment
/// doesn't count.
struct JitHelperNames {
    decorate: String,
    param: String,
    metadata: String,
}

/// Which helpers besides `__decorate` the lowered classes of a file need.
#[derive(Clone, Copy)]
struct JitHelperUses {
    param: bool,
    metadata: bool,
}

impl JitHelperUses {
    fn of(classes: &[JitClassInfo]) -> Self {
        let mut lowered = classes.iter().filter(|class| !class.native_decorators);
        Self {
            param: lowered.clone().any(JitClassInfo::has_param_decorators),
            metadata: lowered.any(JitClassInfo::has_metadata),
        }
    }
}

impl JitHelperNames {
    fn new(program: &Program<'_>) -> Self {
        /// The identifier texts that start like a helper name.
        #[derive(Default)]
        struct Collector(rustc_hash::FxHashSet<String>);
        impl Collector {
            fn note(&mut self, name: &str) {
                if ["__decorate", "__param", "__metadata"].iter().any(|h| name.starts_with(h)) {
                    self.0.insert(name.to_string());
                }
            }
        }
        impl<'a> oxc_ast_visit::Visit<'a> for Collector {
            fn visit_identifier_name(&mut self, it: &oxc_ast::ast::IdentifierName<'a>) {
                self.note(&it.name);
            }
            fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
                self.note(&it.name);
            }
            fn visit_binding_identifier(&mut self, it: &oxc_ast::ast::BindingIdentifier<'a>) {
                self.note(&it.name);
            }
            fn visit_label_identifier(&mut self, it: &oxc_ast::ast::LabelIdentifier<'a>) {
                self.note(&it.name);
            }
            fn visit_jsx_identifier(&mut self, it: &oxc_ast::ast::JSXIdentifier<'a>) {
                self.note(&it.name);
            }
        }
        let mut collector = Collector::default();
        oxc_ast_visit::Visit::visit_program(&mut collector, program);
        let unique = |base: &str| {
            if !collector.0.contains(base) {
                return base.to_string();
            }
            (1u32..)
                .map(|n| format!("{base}_{n}"))
                .find(|name| !collector.0.contains(name))
                .expect("a free name")
        };
        Self {
            decorate: unique("__decorate"),
            param: unique("__param"),
            metadata: unique("__metadata"),
        }
    }

    /// The declarations of the helpers, without `importHelpers`.
    fn declarations(&self, uses: JitHelperUses) -> String {
        let mut text =
            format!("var {} = (this && this.__decorate){DECORATE_HELPER}", self.decorate);
        if uses.param {
            let _ = write!(text, "var {} = (this && this.__param){PARAM_HELPER}", self.param);
        }
        if uses.metadata {
            let _ =
                write!(text, "var {} = (this && this.__metadata){METADATA_HELPER}", self.metadata);
        }
        text.truncate(text.trim_end().len());
        text
    }

    /// Adds `declarations` where TypeScript does: at the top of the file, below
    /// its directives, or the comments that have an empty line below them.
    fn declarations_edit(declarations: &str, source: &str, program: &Program<'_>) -> Edit {
        let last_directive = program.directives.last().map(|directive| directive.span.end);
        let above = last_directive
            .or_else(|| detached_comments_end(source, program))
            .or_else(|| Some(program.hashbang.as_ref()?.span.end));
        if let Some(end) = above {
            Edit::insert(end, format!("\n{declarations}"))
        } else {
            let bom = if source.starts_with('\u{FEFF}') { '\u{FEFF}'.len_utf8() } else { 0 };
            Edit::insert(bom as u32, format!("{declarations}\n"))
        }
        .with_priority(20)
    }

    /// The `__param(0, decorator)` of parameter decorators.
    fn param_calls(&self, decorators: &[(usize, String)]) -> impl Iterator<Item = String> {
        decorators.iter().map(|(index, text)| format!("{}({index}, {text})", self.param))
    }

    /// The `__metadata("design:type", X)` of what `emitDecoratorMetadata` adds.
    fn metadata_calls(&self, metadata: &[MetadataCall]) -> impl Iterator<Item = String> {
        metadata.iter().map(|(key, value)| format!("{}(\"{key}\", {value})", self.metadata))
    }

    /// The `import { __decorate, __param, __metadata } from "tslib";` line,
    /// with the helpers in use.
    fn tslib_import(&self, uses: JitHelperUses) -> String {
        let specifier = |name: &str, local: &str| {
            if name == local { name.to_string() } else { format!("{name} as {local}") }
        };
        let mut specifiers = vec![specifier("__decorate", &self.decorate)];
        if uses.param {
            specifiers.push(specifier("__param", &self.param));
        }
        if uses.metadata {
            specifiers.push(specifier("__metadata", &self.metadata));
        }
        format!("import {{ {} }} from \"tslib\";\n", specifiers.join(", "))
    }
}

/// The end of the comments TypeScript prints ahead of the file's first
/// statement and what it adds before that (`emitDetachedComments`): those at
/// the top, up to an empty line. `None` when no empty line follows them.
fn detached_comments_end(source: &str, program: &Program<'_>) -> Option<u32> {
    let is_empty_line =
        |start: u32, end: u32| source[start as usize..end as usize].matches('\n').count() >= 2;
    let first = program.body.first()?.span().start;
    let mut comments =
        program.comments.iter().map(|comment| comment.span).take_while(|span| span.end <= first);
    let mut last = comments.next()?;
    for comment in comments {
        if is_empty_line(last.end, comment.start) {
            return Some(last.end);
        }
        last = comment;
    }
    is_empty_line(last.end, first).then_some(last.end)
}

/// Every name bound at the program's top level (imports, declarations,
/// variables incl. destructured bindings), for checking that a synthesized
/// name doesn't collide.
fn top_level_binding_names(program: &Program<'_>) -> rustc_hash::FxHashSet<String> {
    let mut names = rustc_hash::FxHashSet::default();
    fn collect_pattern(
        pattern: &oxc_ast::ast::BindingPattern<'_>,
        out: &mut rustc_hash::FxHashSet<String>,
    ) {
        use oxc_ast::ast::BindingPattern;
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                out.insert(id.name.to_string());
            }
            BindingPattern::ObjectPattern(obj) => {
                for prop in &obj.properties {
                    collect_pattern(&prop.value, out);
                }
                if let Some(rest) = &obj.rest {
                    collect_pattern(&rest.argument, out);
                }
            }
            BindingPattern::ArrayPattern(arr) => {
                for el in arr
                    .elements
                    .iter()
                    .filter_map(oxc_ast::ast::ArrayPatternElement::as_binding_pattern)
                {
                    collect_pattern(el, out);
                }
                if let Some(rest) = &arr.rest {
                    collect_pattern(&rest.argument, out);
                }
            }
            BindingPattern::AssignmentPattern(assign) => {
                collect_pattern(&assign.left, out);
            }
        }
    }
    let decl_binding = |decl: &Declaration<'_>, out: &mut rustc_hash::FxHashSet<String>| match decl
    {
        Declaration::VariableDeclaration(var) => {
            for d in &var.declarations {
                collect_pattern(&d.id, out);
            }
        }
        Declaration::FunctionDeclaration(f) => {
            if let Some(id) = &f.id {
                out.insert(id.name.to_string());
            }
        }
        Declaration::ClassDeclaration(c) => {
            if let Some(id) = &c.id {
                out.insert(id.name.to_string());
            }
        }
        Declaration::TSTypeAliasDeclaration(t) => {
            out.insert(t.id.name.to_string());
        }
        Declaration::TSInterfaceDeclaration(i) => {
            out.insert(i.id.name.to_string());
        }
        Declaration::TSEnumDeclaration(e) => {
            out.insert(e.id.name.to_string());
        }
        Declaration::TSNamespaceDeclaration(m) => {
            out.insert(m.id.name.to_string());
        }
        _ => {}
    };
    // `var` binds at module scope even from inside nested blocks and loops
    // (but never from inside a function or class body, which own a scope).
    fn collect_hoisted_vars(stmt: &Statement<'_>, out: &mut rustc_hash::FxHashSet<String>) {
        use oxc_ast::ast::{ForStatementInit, ForStatementLeft};
        match stmt {
            Statement::VariableDeclaration(var) => {
                if var.kind.is_var() {
                    for d in &var.declarations {
                        collect_pattern(&d.id, out);
                    }
                }
            }
            Statement::BlockStatement(block) => {
                for s in &block.body {
                    collect_hoisted_vars(s, out);
                }
            }
            Statement::IfStatement(if_stmt) => {
                collect_hoisted_vars(&if_stmt.consequent, out);
                if let Some(alt) = &if_stmt.alternate {
                    collect_hoisted_vars(alt, out);
                }
            }
            Statement::ForStatement(for_stmt) => {
                if let Some(ForStatementInit::VariableDeclaration(var)) = &for_stmt.init
                    && var.kind.is_var()
                {
                    for d in &var.declarations {
                        collect_pattern(&d.id, out);
                    }
                }
                collect_hoisted_vars(&for_stmt.body, out);
            }
            Statement::ForInStatement(for_in) => {
                if let ForStatementLeft::VariableDeclaration(var) = &for_in.left
                    && var.kind.is_var()
                {
                    for d in &var.declarations {
                        collect_pattern(&d.id, out);
                    }
                }
                collect_hoisted_vars(&for_in.body, out);
            }
            Statement::ForOfStatement(for_of) => {
                if let ForStatementLeft::VariableDeclaration(var) = &for_of.left
                    && var.kind.is_var()
                {
                    for d in &var.declarations {
                        collect_pattern(&d.id, out);
                    }
                }
                collect_hoisted_vars(&for_of.body, out);
            }
            Statement::WhileStatement(w) => collect_hoisted_vars(&w.body, out),
            Statement::DoWhileStatement(dw) => collect_hoisted_vars(&dw.body, out),
            Statement::LabeledStatement(l) => collect_hoisted_vars(&l.body, out),
            Statement::WithStatement(w) => collect_hoisted_vars(&w.body, out),
            Statement::SwitchStatement(switch) => {
                for case in &switch.cases {
                    for s in &case.consequent {
                        collect_hoisted_vars(s, out);
                    }
                }
            }
            Statement::TryStatement(try_stmt) => {
                for s in &try_stmt.block.body {
                    collect_hoisted_vars(s, out);
                }
                if let Some(handler) = &try_stmt.handler {
                    for s in &handler.body.body {
                        collect_hoisted_vars(s, out);
                    }
                }
                if let Some(fin) = &try_stmt.finalizer {
                    for s in &fin.body {
                        collect_hoisted_vars(s, out);
                    }
                }
            }
            // Declarations introduce their own scope; other statements hold
            // no statements. `TSModuleDeclaration` bodies are namespace-scoped.
            _ => {}
        }
    }
    for stmt in &program.body {
        match stmt {
            Statement::ImportDeclaration(import) => {
                if let Some(specifiers) = &import.specifiers {
                    for spec in specifiers {
                        let local = match spec {
                            oxc_ast::ast::ImportDeclarationSpecifier::ImportSpecifier(s) => {
                                &s.local.name
                            }
                            oxc_ast::ast::ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                                &s.local.name
                            }
                            oxc_ast::ast::ImportDeclarationSpecifier::ImportNamespaceSpecifier(
                                s,
                            ) => &s.local.name,
                        };
                        names.insert(local.to_string());
                    }
                }
            }
            Statement::TSImportEqualsDeclaration(import_eq) => {
                names.insert(import_eq.id.name.to_string());
            }
            Statement::ExportAllDeclaration(export_all) => {
                // `export * as X from 'm'` binds X locally; `export *` doesn't.
                if let Some(exported) = &export_all.exported
                    && let Some(name) = exported.identifier_name()
                {
                    names.insert(name.to_string());
                }
            }
            Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                    if let Some(id) = &class.id {
                        names.insert(id.name.to_string());
                    }
                }
                ExportDefaultDeclarationKind::FunctionDeclaration(func) => {
                    if let Some(id) = &func.id {
                        names.insert(id.name.to_string());
                    }
                }
                ExportDefaultDeclarationKind::TSInterfaceDeclaration(iface) => {
                    names.insert(iface.id.name.to_string());
                }
                _ => {}
            },
            Statement::ExportDeclaration(export) => {
                decl_binding(&export.declaration, &mut names);
            }
            _ => {
                if let Some(decl) = stmt.as_declaration() {
                    decl_binding(decl, &mut names);
                } else {
                    collect_hoisted_vars(stmt, &mut names);
                }
            }
        }
    }
    names
}

/// Names for the temporaries of computed member keys ([`JitMemberKey::Temp`]),
/// in TypeScript's sequence (`_a` to `_z` without `_i` and `_n`, then `_0`,
/// `_1`, ...), and for the alias of a class ([`JitSelfAlias`]), skipping every
/// name the file uses.
#[derive(Default)]
struct JitKeyTemps {
    taken: Option<rustc_hash::FxHashSet<String>>,
    count: u32,
}

impl JitKeyTemps {
    /// Give `info` a temporary for each of its computed member keys.
    fn assign(&mut self, info: &mut JitClassInfo, program: &Program<'_>) {
        let needed = info
            .non_angular_member_decorators
            .iter()
            .filter(|member| matches!(member.key, JitMemberKey::Temp(_)))
            .count();
        info.key_temps = (0..needed).map(|_| self.next(program)).collect();
    }

    /// The first free of `<class_name>_1`, `<class_name>_2`, ...
    fn next_alias(&mut self, class_name: &str, program: &Program<'_>) -> String {
        let taken = self.taken(program);
        (1..)
            .map(|n| format!("{class_name}_{n}"))
            .find(|name| taken.insert(name.clone()))
            .expect("a free name")
    }

    /// Every name the file uses, and those given out.
    fn taken(&mut self, program: &Program<'_>) -> &mut rustc_hash::FxHashSet<String> {
        self.taken.get_or_insert_with(|| {
            #[derive(Default)]
            struct Names(rustc_hash::FxHashSet<String>);
            impl<'a> oxc_ast_visit::Visit<'a> for Names {
                fn visit_identifier_reference(
                    &mut self,
                    it: &oxc_ast::ast::IdentifierReference<'a>,
                ) {
                    self.0.insert(it.name.to_string());
                }
                fn visit_binding_identifier(&mut self, it: &oxc_ast::ast::BindingIdentifier<'a>) {
                    self.0.insert(it.name.to_string());
                }
            }
            let mut names = Names::default();
            oxc_ast_visit::Visit::visit_program(&mut names, program);
            names.0
        })
    }

    fn next(&mut self, program: &Program<'_>) -> String {
        loop {
            let count = self.count;
            self.count += 1;
            // TypeScript keeps `_i` and `_n` for loop variables.
            if count == 8 || count == 13 {
                continue;
            }
            let name = if count < 26 {
                format!("_{}", char::from(b'a' + count as u8))
            } else {
                format!("_{}", count - 26)
            };
            if self.taken(program).insert(name.clone()) {
                return name;
            }
        }
    }
}

/// The synthesized name for a jit-forced class with no `id` — upstream's JIT
/// downleveling registers the node regardless of a name, so `export default
/// @Component({ jit: true, ... }) class {}` still opts out of AOT. The
/// `default_N` shape matches TypeScript's own emit for anonymous default
/// exports; `taken` is the file's top-level bindings plus names already
/// synthesized.
fn synthetic_default_name(taken: &mut rustc_hash::FxHashSet<String>) -> String {
    let mut n = 1;
    loop {
        let name = format!("default_{n}");
        if taken.insert(name.clone()) {
            return name;
        }
        n += 1;
    }
}

/// Collect the [`JitClassInfo`] for one class: all class-level decorator spans
/// and texts (the primary Angular decorator's text rewritten for resources,
/// the rest verbatim), constructor parameters, and member decorators.
///
/// `angular_decorator` is `None` for a class the whole-file JIT path lowers
/// only for its Angular member or parameter decorators. Like ngtsc's
/// `transformClassDeclaration` (`downlevel_decorators_transform.ts`), the
/// constructor parameters are kept only when a class decorator or a parameter
/// decorator is Angular's. `synthesize_signal_apis` says whether initializer
/// APIs get their decorators, and `scope` how the decorators are read.
///
/// Shared by the whole-file JIT path and the `jit: true` opt-out in the AOT
/// path (`find_jit_forced_decorator`), which upstream registers in
/// `jitDeclarationRegistry` and downlevels through the same JIT transform.
#[allow(clippy::too_many_arguments)]
fn collect_jit_class_info<'a>(
    allocator: &'a Allocator,
    source: &str,
    class: &'a oxc_ast::ast::Class<'a>,
    class_name: String,
    stmt_start: u32,
    is_exported: bool,
    is_default_export: bool,
    angular_decorator: Option<(&oxc_ast::ast::Decorator<'a>, AngularDecoratorKind)>,
    resource_counter: &mut u32,
    resource_imports: &mut std::vec::Vec<(String, String)>,
    string_consts: &crate::directive::StringConsts<'a>,
    core_namespace: &str,
    synthesize_signal_apis: bool,
    scope: JitDecoratorScope<'_>,
) -> JitClassInfo {
    let mut all_class_decorator_spans: std::vec::Vec<Span> = std::vec::Vec::new();
    let mut all_class_decorator_texts: std::vec::Vec<String> = std::vec::Vec::new();

    for dec in &class.decorators {
        all_class_decorator_spans.push(dec.span);

        // Check if this is the Angular decorator that needs special text transformation
        if let Some((angular_decorator, decorator_kind)) = angular_decorator
            && dec.span == angular_decorator.span
        {
            let text = build_jit_decorator_text(
                allocator,
                source,
                dec,
                decorator_kind,
                resource_counter,
                resource_imports,
                string_consts,
                scope,
            );
            all_class_decorator_texts.push(text);
        } else {
            // Non-Angular decorator: extract expression text from source (without @)
            all_class_decorator_texts
                .push(signal_debug_name::source_text(source, dec.expression.span()).into_owned());
        }
    }

    let has_angular_decorator = angular_decorator.is_some()
        || class.decorators.iter().any(|d| {
            crate::directive::is_angular_core_decorator(d, Some(string_consts))
                && !scope.binds_locally(&d.expression)
        });

    let mut info = JitClassInfo {
        class_name,
        all_class_decorator_spans,
        stmt_start,
        class_start: class.span.start,
        class_body_end: class.body.span.end,
        is_exported,
        is_default_export,
        ctor_params: None,
        member_decorators: std::vec::Vec::new(),
        all_class_decorator_texts,
        param_decorator_texts: std::vec::Vec::new(),
        dropped_decorators: std::vec::Vec::new(),
        metadata: std::vec::Vec::new(),
        non_angular_member_decorators: std::vec::Vec::new(),
        restructure: false,
        namespace: None,
        has_angular_decorator,
        synthesize_signal_apis,
        synthesized_signal_apis: false,
        initializer_api_errors: std::vec::Vec::new(),
        key_temps: std::vec::Vec::new(),
        self_alias: None,
        native_decorators: false,
    };
    read_jit_class_members(&mut info, source, class, string_consts, core_namespace, scope);
    info.restructure = !info.all_class_decorator_texts.is_empty()
        || !info.param_decorator_texts.is_empty()
        || (class.id.is_none() && !info.non_angular_member_decorators.is_empty());
    info
}

/// Fill in the constructor parameters and the member decorators of `info`.
/// The whole-file JIT path reads them again once the classes lowered inside
/// the decorators have their edits (`scope.nested`).
fn read_jit_class_members(
    info: &mut JitClassInfo,
    source: &str,
    class: &oxc_ast::ast::Class<'_>,
    string_consts: &crate::directive::StringConsts<'_>,
    core_namespace: &str,
    scope: JitDecoratorScope<'_>,
) {
    // Extract constructor parameters for ctorParameters, and the other
    // parameter decorators for the class's `__decorate`.
    let (ctor_params, param_decorator_texts, dropped_decorators) =
        extract_jit_ctor_params(source, class, string_consts, scope);
    info.ctor_params = ctor_params.filter(|params| {
        info.has_angular_decorator || params.iter().any(|p| !p.decorators.is_empty())
    });
    info.param_decorator_texts = param_decorator_texts;
    info.dropped_decorators = dropped_decorators;
    if !info.all_class_decorator_texts.is_empty() || !info.param_decorator_texts.is_empty() {
        info.metadata = scope.metadata.map(|types| types.of_class(class)).unwrap_or_default();
    }

    // Extract Angular and non-Angular member decorators.
    (
        info.member_decorators,
        info.non_angular_member_decorators,
        info.synthesized_signal_apis,
        info.initializer_api_errors,
    ) = extract_all_jit_member_decorators(
        source,
        class,
        string_consts,
        core_namespace,
        info.synthesize_signal_apis,
        scope,
        &mut info.dropped_decorators,
    );
}

/// What goes behind a class comes ahead of all that goes to the next statement,
/// which can start right there.
const AFTER_CLASS_PRIORITY: i32 = 30;

/// Generate the text edits that downlevel one class to JIT output:
/// decorator removal, `export class X` → `let X = class X` restructuring,
/// `ctorParameters`/`propDecorators` statics, member/class `__decorate` calls,
/// and the re-export.
///
/// `extra_statics` (e.g. `static ɵfac/ɵprov` for a class that is also
/// `@Injectable`, which still compiles when `jit: true` opts the primary
/// decorator out) is inserted before `ctorParameters`, matching upstream where
/// the Ivy transform runs first and the JIT transform appends its statics.
/// `after_class_extra` (e.g. the injectable's `setClassMetadata`) is appended
/// after the export statement, matching Ivy's compile-statement placement.
fn jit_class_edits(
    source: &str,
    class: &oxc_ast::ast::Class<'_>,
    jit_info: &JitClassInfo,
    helpers: &JitHelperNames,
    extra_statics: &str,
    after_class_extra: &str,
    edits: &mut std::vec::Vec<Edit>,
) {
    // Remove ALL class-level decorators (including @ and trailing whitespace)
    remove_decorators(source, jit_info.all_class_decorator_spans.iter().copied(), edits);

    // Remove ALL member decorators and constructor param decorators
    {
        let mut decorator_spans: std::vec::Vec<Span> = std::vec::Vec::new();
        super::decorator::collect_all_constructor_decorator_spans(class, &mut decorator_spans);
        super::decorator::collect_all_member_decorator_spans(class, &mut decorator_spans);
        remove_decorators(source, decorator_spans, edits);
    }

    // Extra (Ivy) statics, then ctorParameters and propDecorators, which go
    // inside the class body (before closing `}`).
    let mut class_statics = String::new();
    if !extra_statics.is_empty() {
        class_statics.push_str(&format!("\n{};", extra_statics));
    }
    if let Some(ctor_text) = build_ctor_parameters_text(jit_info.ctor_params.as_deref()) {
        class_statics.push_str(&format!("\n{};", ctor_text));
    }
    if let Some(prop_text) = build_prop_decorators_text(&jit_info.member_decorators) {
        class_statics.push_str(&format!("\n{};", prop_text));
    }
    separate_members(source, class, |_| true, !class_statics.is_empty(), edits);

    // Class restructuring: `export class X` → `let X = class X`. `class_start`
    // includes the decorators (their deletes begin there), so the replace ends
    // at `class_start`, never inside them. A class with no class-level
    // decorators left stays a declaration, as in TypeScript's emit.
    if jit_info.restructure {
        let insert_start =
            if jit_info.is_exported || jit_info.is_default_export || jit_info.namespace.is_some() {
                jit_info.stmt_start
            } else {
                jit_info.class_start
            };
        // A static initializer runs before `A_1 = class A {}` assigns.
        let has_static_initializer = !class_statics.is_empty()
            || class.body.body.iter().any(|element| {
                use oxc_ast::ast::ClassElement;
                matches!(element, ClassElement::StaticBlock(_))
                    || matches!(element, ClassElement::PropertyDefinition(p) if p.r#static)
                    || matches!(element, ClassElement::AccessorProperty(p) if p.r#static)
            });
        let alias = match &jit_info.self_alias {
            Some(alias) if has_static_initializer => {
                let assign = format!(" static {{ {} = this; }}", alias.name);
                edits.push(Edit::insert(class.body.span.start + 1, assign).with_priority(1));
                String::new()
            }
            Some(alias) => format!("{} = ", alias.name),
            None => String::new(),
        };
        edits.push(Edit::replace(
            insert_start,
            jit_info.class_start,
            format!("let {} = {alias}", jit_info.class_name),
        ));
    }
    if let Some(alias) = &jit_info.self_alias {
        let reads = alias.reads.iter();
        edits.extend(reads.map(|read| Edit::replace(read.start, read.end, alias.name.clone())));
    }

    // For abstract classes, strip the `abstract` keyword: class expressions
    // can't be abstract.
    if jit_info.restructure
        && let Some(keyword) = abstract_keyword(source, class)
    {
        edits.push(Edit::delete(keyword.start, keyword.end));
    }

    if !class_statics.is_empty() {
        class_statics.push('\n');
        edits.push(Edit::insert(jit_info.class_body_end - 1, class_statics));
    }

    // After class body, add member __decorate calls, then class __decorate call, then export
    let mut after_class = String::from(if jit_info.restructure { ";\n" } else { "\n" });

    // The key each member `__decorate` names. A computed key is evaluated
    // once into a temporary (`[_a = key]`), in source order. TypeScript
    // declares the temporaries with a hoisted `var` at the top of the scope;
    // a `var` after the class is hoisted the same way.
    let mut key_temps = jit_info.key_temps.iter();
    let member_keys: std::vec::Vec<String> = jit_info
        .non_angular_member_decorators
        .iter()
        .map(|member_dec| match &member_dec.key {
            JitMemberKey::Name(name) => format!("\"{}\"", escape_js_string(name)),
            JitMemberKey::Literal(text) => text.clone(),
            JitMemberKey::Temp(key_start) => {
                let temp = key_temps.next().expect("a temporary for each computed key").clone();
                edits.push(Edit::insert(*key_start, format!("{temp} = ")));
                temp
            }
        })
        .collect();
    let alias = jit_info.self_alias.as_ref().map(|alias| alias.name.as_str());
    let temps: std::vec::Vec<&str> =
        jit_info.key_temps.iter().map(String::as_str).chain(alias).collect();
    if !temps.is_empty() {
        let _ = writeln!(after_class, "var {};", temps.join(", "));
    }

    // Emit __decorate() for non-Angular member decorators (before class __decorate).
    // Match TypeScript's ordering: instance (prototype) members first, then static members.
    // Within each group, preserve source declaration order.
    let members = jit_info.non_angular_member_decorators.iter().zip(&member_keys);
    for (member_dec, key) in
        members.clone().filter(|(m, _)| !m.is_static).chain(members.filter(|(m, _)| m.is_static))
    {
        let target = if member_dec.is_static {
            jit_info.class_name.clone()
        } else {
            format!("{}.prototype", jit_info.class_name)
        };
        // TypeScript uses `null` for methods/accessors (reads existing descriptor)
        // and `void 0` for properties (no existing descriptor).
        let desc = if member_dec.is_property { "void 0" } else { "null" };
        let mut decorators = member_dec.decorator_texts.clone();
        decorators.extend(helpers.param_calls(&member_dec.param_decorator_texts));
        decorators.extend(helpers.metadata_calls(&member_dec.metadata));
        after_class.push_str(&format!(
            "{}([{}], {}, {}, {});\n",
            helpers.decorate,
            decorators.join(", "),
            target,
            key,
            desc
        ));
    }

    // Emit class-level __decorate() with ALL class decorators
    let param_decorator_texts = helpers.param_calls(&jit_info.param_decorator_texts);
    let all_decorator_text = jit_info
        .all_class_decorator_texts
        .iter()
        .cloned()
        .chain(param_decorator_texts)
        .chain(helpers.metadata_calls(&jit_info.metadata))
        .collect::<std::vec::Vec<_>>()
        .join(",\n    ");
    if !all_decorator_text.is_empty() {
        let alias = alias.map(|alias| format!("{alias} = ")).unwrap_or_default();
        after_class.push_str(&format!(
            "{} = {alias}{}([\n    {}\n], {});\n",
            jit_info.class_name, helpers.decorate, all_decorator_text, jit_info.class_name
        ));
    }

    if jit_info.restructure && jit_info.is_exported {
        after_class.push_str(&format!("export {{ {} }};\n", jit_info.class_name));
    } else if jit_info.restructure && jit_info.is_default_export {
        after_class.push_str(&format!("export default {};\n", jit_info.class_name));
    } else if let Some(namespace) = jit_info.namespace.as_ref().filter(|_| jit_info.restructure) {
        after_class.push_str(&format!("{namespace}.{0} = {0};\n", jit_info.class_name));
    }

    // Ivy compile statements (setClassMetadata for a co-located @Injectable)
    // land after the class statement, i.e. after the downleveled export.
    if !after_class_extra.is_empty() {
        after_class.push_str(after_class_extra);
    }

    if after_class != "\n" {
        let insert = Edit::insert(jit_info.class_body_end, after_class);
        edits.push(insert.with_priority(AFTER_CLASS_PRIORITY));
    }
}

/// Removes the decorators at `spans`, with the blanks behind them. The `@` and
/// the `)` of a decorator end the words next to it, so none of them has to be
/// there: a blank takes the place of `@Component()` in `export@Component()class`.
fn remove_decorators(
    source: &str,
    spans: impl IntoIterator<Item = Span>,
    edits: &mut std::vec::Vec<Edit>,
) {
    let is_word = |c: char| c == '\\' || oxc_syntax::identifier::is_identifier_part(c);
    let is_blank = |byte: &u8| matches!(byte, b' ' | b'\t' | b'\n' | b'\r');
    let mut spans: std::vec::Vec<Span> = spans.into_iter().collect();
    spans.sort_unstable();
    let mut removed_until = 0;
    let mut follows_word = false;
    for span in spans {
        // What precedes the first of several decorators in a row, precedes all of them.
        if span.start != removed_until {
            let before = &source[..span.start as usize];
            follows_word =
                !before.as_bytes().last().is_some_and(is_blank) && before.ends_with(is_word);
        }
        let behind = &source[span.end as usize..];
        let blanks = behind.bytes().take_while(|byte| is_blank(byte)).count();
        let rest = &behind[blanks..];
        removed_until = span.end + blanks as u32;
        let between = if follows_word && rest.starts_with(is_word) { " " } else { "" };
        edits.push(Edit::replace(span.start, removed_until, between.to_string()));
    }
}

/// Adds the `;` that a property without one needs when the decorators of the
/// next member are removed: `a = 1` and `['b'] = 2` on the line below are one
/// expression without the `@Input()` between them. The same for the last one,
/// if `gets_statics` puts a `static` member behind it. TypeScript prints them
/// all.
fn separate_members(
    source: &str,
    class: &oxc_ast::ast::Class<'_>,
    is_removed: impl Fn(Span) -> bool,
    gets_statics: bool,
    edits: &mut std::vec::Vec<Edit>,
) {
    use oxc_ast::ast::{ClassElement, PropertyKey};

    let mut members = class.body.body.iter().peekable();
    while let Some(previous) = members.next() {
        let (key, has_type, has_value) = match previous {
            ClassElement::PropertyDefinition(it) => {
                (&it.key, it.type_annotation.is_some(), it.value.is_some())
            }
            ClassElement::AccessorProperty(it) => {
                (&it.key, it.type_annotation.is_some(), it.value.is_some())
            }
            _ => continue,
        };
        let end = previous.span().end;
        if source[..end as usize].ends_with(';') {
            continue;
        }
        // A name that is a modifier of the next one, on any line.
        let is_modifier = !has_value
            && !has_type
            && matches!(key, PropertyKey::StaticIdentifier(id)
                if matches!(id.name.as_str(), "get" | "set" | "static"));
        let continues = match members.peek() {
            Some(member) => {
                let decorators = match member {
                    ClassElement::PropertyDefinition(it) => &it.decorators,
                    ClassElement::MethodDefinition(it) => &it.decorators,
                    ClassElement::AccessorProperty(it) => &it.decorators,
                    _ => continue,
                };
                let Some(last) = decorators.last() else { continue };
                if !(is_modifier || has_value)
                    || !decorators.iter().all(|decorator| is_removed(decorator.span))
                {
                    continue;
                }
                let rest = crate::directive::skip_trivia(source, last.span.end as usize);
                let rest = &source[rest..];
                let word = &rest[..rest.bytes().take_while(u8::is_ascii_alphanumeric).count()];
                is_modifier || rest.starts_with(['[', '*']) || matches!(word, "in" | "instanceof")
            }
            None => is_modifier && gets_statics,
        };
        if continues {
            // Ahead of the statics.
            edits.push(Edit::insert(end, ";".to_string()).with_priority(1));
        }
    }
}

/// The `abstract` of `class`. The tree has no node for it: it is one of the
/// modifiers between the last decorator and `class`, where only comments can
/// stand too, which can hold any of these words.
fn abstract_keyword(source: &str, class: &oxc_ast::ast::Class<'_>) -> Option<Span> {
    if !class.r#abstract {
        return None;
    }
    let mut start = class.decorators.last().map_or(class.span.start, |last| last.span.end) as usize;
    loop {
        start = crate::directive::skip_trivia(source, start);
        let word = source[start..].bytes().take_while(u8::is_ascii_alphabetic).count();
        match &source[start..start + word] {
            "abstract" => return Some(Span::new(start as u32, (start + word) as u32)),
            "class" | "" => return None,
            _ => start += word,
        }
    }
}

/// The text edits for a class with decorators of JavaScript, which TypeScript
/// lowers (see [`TransformOptions::experimental_decorators`]): what ngtsc's
/// JIT transform does to the class. Its Angular decorators of members and
/// constructor parameters become `propDecorators` and `ctorParameters`.
///
/// For `extra_statics` and `after_class_extra`, see [`jit_class_edits`].
fn jit_native_class_edits(
    source: &str,
    class: &oxc_ast::ast::Class<'_>,
    jit_info: &JitClassInfo,
    extra_statics: &str,
    after_class_extra: &str,
    edits: &mut std::vec::Vec<Edit>,
) {
    // The text with the imports of the resources.
    for (decorator, text) in class.decorators.iter().zip(&jit_info.all_class_decorator_texts) {
        let span = decorator.expression.span();
        if signal_debug_name::source_text(source, span) != text.as_str() {
            edits.push(Edit::replace(span.start, span.end, text.clone()));
        }
    }

    let replaced: std::vec::Vec<Span> = jit_info.replaced_decorators().copied().collect();
    remove_decorators(source, replaced.iter().copied(), edits);

    let statics: String = [
        Some(extra_statics.to_string()).filter(|statics| !statics.is_empty()),
        build_ctor_parameters_text(jit_info.ctor_params.as_deref()),
        build_prop_decorators_text(&jit_info.member_decorators),
    ]
    .into_iter()
    .flatten()
    .map(|text| format!("\n{text};"))
    .collect();
    separate_members(source, class, |span| replaced.contains(&span), !statics.is_empty(), edits);
    if !statics.is_empty() {
        edits.push(Edit::insert(jit_info.class_body_end - 1, format!("{statics}\n")));
    }

    if !after_class_extra.is_empty() {
        let insert = Edit::insert(jit_info.class_body_end, format!("\n{after_class_extra}"));
        edits.push(insert.with_priority(AFTER_CLASS_PRIORITY));
    }
}

/// Looks for a decorator that isn't Angular's.
struct OtherDecorators<'s, 'a> {
    consts: &'s crate::directive::StringConsts<'a>,
    scope: JitDecoratorScope<'s>,
    found: bool,
}

impl<'s, 'a> OtherDecorators<'s, 'a> {
    fn new(consts: &'s crate::directive::StringConsts<'a>, scope: JitDecoratorScope<'s>) -> Self {
        Self { consts, scope, found: false }
    }
}

impl<'a> oxc_ast_visit::Visit<'a> for OtherDecorators<'_, '_> {
    fn visit_decorator(&mut self, it: &oxc_ast::ast::Decorator<'a>) {
        self.found = self.found
            || !crate::directive::is_angular_core_decorator(it, Some(self.consts))
            || self.scope.binds_locally(&it.expression);
        oxc_ast_visit::walk::walk_decorator(self, it);
    }
}

/// A class declaration the whole-file JIT path may lower.
struct JitClassSite<'a> {
    class: &'a oxc_ast::ast::Class<'a>,
    /// Start of the `export` statement, or of the class.
    stmt_start: u32,
    is_exported: bool,
    is_default_export: bool,
    /// The innermost namespace the class is exported from, where `export`
    /// can't become `export { X }`.
    namespace: Option<&'a oxc_ast::ast::TSNamespaceDeclaration<'a>>,
}

/// Every class declaration of a file, nested ones included, in source order.
///
/// Mirrors ngtsc's `decoratorDownlevelVisitor` (`downlevel_decorators_transform.ts`),
/// which transforms each `ClassDeclaration` it meets through `ts.visitEachChild`.
/// `transformClassDeclaration` visits only the members, with their decorators,
/// not the class decorators or the `extends` clause. A class expression isn't
/// transformed, but all of it is walked. Anything ambient (`declare`) is
/// skipped: it has no output.
#[derive(Default)]
struct JitClassCollector<'a> {
    classes: std::vec::Vec<JitClassSite<'a>>,
    /// Set by the `export` statement around the next class.
    export: Option<(u32, bool)>,
    namespaces: std::vec::Vec<&'a oxc_ast::ast::TSNamespaceDeclaration<'a>>,
}

impl<'a> oxc_ast_visit::Visit<'a> for JitClassCollector<'a> {
    fn visit_export_declaration(&mut self, it: &oxc_ast::ast::ExportDeclaration<'a>) {
        if matches!(it.declaration, Declaration::ClassDeclaration(_)) {
            self.export = Some((it.span.start, false));
        }
        oxc_ast_visit::walk::walk_export_declaration(self, it);
    }

    fn visit_export_default_declaration(
        &mut self,
        it: &oxc_ast::ast::ExportDefaultDeclaration<'a>,
    ) {
        if matches!(it.declaration, ExportDefaultDeclarationKind::ClassDeclaration(_)) {
            self.export = Some((it.span.start, true));
        }
        oxc_ast_visit::walk::walk_export_default_declaration(self, it);
    }

    fn visit_ts_namespace_declaration(&mut self, it: &oxc_ast::ast::TSNamespaceDeclaration<'a>) {
        if it.declare {
            return;
        }
        self.namespaces.push(self.alloc(it));
        oxc_ast_visit::walk::walk_ts_namespace_declaration(self, it);
        self.namespaces.pop();
    }

    fn visit_ts_external_module_declaration(
        &mut self,
        _it: &oxc_ast::ast::TSExternalModuleDeclaration<'a>,
    ) {
    }

    fn visit_ts_global_declaration(&mut self, _it: &oxc_ast::ast::TSGlobalDeclaration<'a>) {}

    fn visit_class(&mut self, it: &oxc_ast::ast::Class<'a>) {
        let export = self.export.take();
        if it.declare {
            return;
        }
        if !it.is_declaration() {
            oxc_ast_visit::walk::walk_class(self, it);
            return;
        }
        let class = self.alloc(it);
        let namespace = export.and(self.namespaces.last().copied());
        self.classes.push(JitClassSite {
            class,
            stmt_start: export.map_or(class.span.start, |(start, _)| start),
            is_exported: namespace.is_none() && matches!(export, Some((_, false))),
            is_default_export: namespace.is_none() && matches!(export, Some((_, true))),
            namespace,
        });
        self.visit_class_body(&it.body);
    }
}

/// The error for a `@Service` that the target version doesn't have. ngtsc has
/// none: there TypeScript finds no such export in `@angular/core`.
fn service_version_error(
    class_name: &str,
    decorator: &oxc_ast::ast::Decorator<'_>,
) -> OxcDiagnostic {
    OxcDiagnostic::error(format!(
        "The @Service decorator on '{class_name}' requires Angular v22 or later."
    ))
    .with_label(decorator.span)
}

/// JIT mode produces output compatible with Angular's JIT runtime compiler:
/// - Decorators are downleveled using TypeScript's `__decorate`
/// - `templateUrl` is replaced with `angular:jit:template:file;` imports
/// - `styleUrl`/`styleUrls` are replaced with `angular:jit:style:file;` imports
/// - Constructor parameters are emitted as `ctorParameters` static property
/// - Templates are NOT compiled (the runtime JIT compiler handles that)
fn transform_angular_file_jit(
    allocator: &Allocator,
    path: &str,
    source: &str,
    options: &TransformOptions,
) -> TransformResult {
    let mut result = TransformResult::new();
    if !source_fits(source) {
        result.diagnostics.push(too_deep_source());
        return result;
    }

    // 1. Parse the TypeScript file
    let source_type = SourceType::from_path(path).unwrap_or_default();
    let parser_ret = Parser::new(allocator, source, source_type).parse();

    if !parser_ret.diagnostics.is_empty() {
        for error in parser_ret.diagnostics {
            let labels = error.labels.iter().cloned();
            result.diagnostics.push(OxcDiagnostic::error(error.to_string()).with_labels(labels));
        }
    }

    // 2. Import elision is DISABLED in JIT mode.
    // JIT mode needs all imports preserved because constructor parameter types
    // are referenced at runtime in ctorParameters. Angular's TS JIT transform
    // patches TypeScript's import elision for the same reason.

    // Collect file-scope string consts so the JIT decorator rewriter can fold
    // identifier and template-literal references in `templateUrl` / `styleUrl`
    // / `styleUrls`, matching the AOT metadata extraction path.
    let string_consts = collect_string_consts(allocator, &parser_ret.program);
    #[cfg(feature = "cross_file_elision")]
    let string_consts = string_consts.with_iterator_value(iterator_has_value(options, path));

    // The bindings, to resolve the decorators of nested classes. Semantic
    // errors are dropped, as in the AOT path. ngtsc's source-file rules
    // (UNSUPPORTED_INITIALIZER_API_USAGE) are part of its type check, which a
    // JIT build doesn't run.
    let bindings =
        LazyBindings { program: &parser_ret.program, source, semantic: std::cell::OnceCell::new() };
    let scope = JitDecoratorScope {
        nested: &[],
        angular_version: options.angular_version,
        ..Default::default()
    };

    // Build an import map so `find_angular_decorator` can verify that a bare
    // `@Service()` is actually Angular's, not a same-named decorator from
    // another library.
    #[cfg_attr(not(feature = "cross_file_elision"), expect(unused_mut))]
    let mut import_map =
        build_import_map(allocator, &parser_ret.program.body, options.resolved_imports.as_ref());

    // With `resolve_imported_values`, a constructor parameter type imported
    // from a `const enum`, interface or type alias in another file is
    // `type: undefined` in `ctorParameters`, as ngtsc's downlevel transform
    // writes it (`symbolIsRuntimeValue` is false for them).
    #[cfg(feature = "cross_file_elision")]
    let cross_file_analyzer: Option<CrossFileAnalyzer> =
        if options.resolve_imported_values { new_cross_file_analyzer(path, options) } else { None };
    #[cfg(feature = "cross_file_elision")]
    let declared_classes = match &cross_file_analyzer {
        Some(_) => crate::util::declared_classes(&parser_ret.program),
        None => std::vec::Vec::new(),
    };
    #[cfg(feature = "cross_file_elision")]
    let string_consts = match &cross_file_analyzer {
        Some(analyzer) => {
            imported_type_ends(&declared_classes, &mut import_map, analyzer, path, None)
                .record(string_consts)
        }
        None => string_consts,
    };

    #[cfg(feature = "cross_file_elision")]
    let decorator_metadata = cross_file_analyzer.as_ref().and_then(|analyzer| {
        DecoratorMetadata::new(
            bindings.scoping(),
            &string_consts,
            Some(analyzer),
            path,
            strict_by_default(options),
        )
    });
    #[cfg(feature = "cross_file_elision")]
    let scope = JitDecoratorScope {
        metadata: decorator_metadata.as_ref().map(|types| types as &dyn TypeMetadata),
        ..scope
    };

    // With `resolve_imported_values`, reads of other files' ambient `const
    // enum`s are inlined, and exports with no runtime value dropped.
    #[cfg(feature = "cross_file_elision")]
    let imported_enum_reads = cross_file_analyzer.as_ref().map(|analyzer| {
        super::ambient_enum_reads::collect_imported_reads(
            &parser_ret.program,
            &declared_classes,
            None,
            bindings.scoping(),
            analyzer,
            path,
        )
    });
    #[cfg(not(feature = "cross_file_elision"))]
    let imported_enum_reads: Option<super::ambient_enum_reads::ImportedEnumReads> = None;

    // How synthesized `propDecorators` reference `@angular/core` (`i0.Input`).
    let (core_namespace, core_namespace_imported) =
        jit_angular_core_namespace(&parser_ret.program, allocator, options.angular_version);

    // Whether TypeScript has to lower the file. It sees no other file then, so
    // the reads of ambient enums are edits, as in AOT output.
    let native_decorators = !has_experimental_decorators(options, path) && {
        let scope = JitDecoratorScope { bindings: Some(&bindings), ..scope };
        let mut decorators = OtherDecorators::new(&string_consts, scope);
        oxc_ast_visit::Visit::visit_program(&mut decorators, &parser_ret.program);
        decorators.found
    };
    let enum_reads_scope = native_decorators.then(|| {
        let mut enum_reads = signal_debug_name::SignalDebugNames::default();
        let (sites, unused_aliases) =
            super::ambient_enum_reads::collect_local_reads(&parser_ret.program, bindings.scoping());
        let sites = sites.iter();
        #[cfg(feature = "cross_file_elision")]
        let sites = sites.chain(imported_enum_reads.iter().flat_map(|reads| &reads.sites));
        for site in sites {
            let text = super::ambient_enum_reads::inlined_text(site, source);
            enum_reads.add_inlined_read(site.span, text, site.value.clone());
        }
        for span in unused_aliases {
            enum_reads.add_removed_statement(span);
        }
        signal_debug_name::FileDebugNames::enter(source, enum_reads)
    });

    // 3. Walk the AST for every class declaration, nested ones included, like
    // ngtsc's `decoratorDownlevelVisitor`.
    let mut collector = JitClassCollector::default();
    oxc_ast_visit::Visit::visit_program(&mut collector, &parser_ret.program);

    let mut jit_classes: std::vec::Vec<JitClassInfo> = std::vec::Vec::new();
    let mut jit_class_nodes: std::vec::Vec<&oxc_ast::ast::Class<'_>> = std::vec::Vec::new();
    let mut resource_counter: u32 = 0;
    let mut resource_imports: std::vec::Vec<(String, String)> = std::vec::Vec::new();
    // Lazily collected once an anonymous (nameless) class needs a synthesized
    // name — then kept as the pool of taken names.
    let mut taken_names: Option<rustc_hash::FxHashSet<String>> = None;

    // The classes whose initializer APIs got decorators: ngtsc's initializer
    // API transform (`initializer_api_transforms/transform.ts`) doesn't visit
    // the classes inside them.
    let mut synthesized_class_spans: std::vec::Vec<Span> = std::vec::Vec::new();
    let mut key_temps = JitKeyTemps::default();
    // The name a namespace's export goes through when the namespace's own
    // name is shadowed in its body (see `namespace` below).
    let mut namespace_param_placeholder: Option<String> = None;
    let mut has_changed_class = false;

    for site in collector.classes {
        let class = site.class;
        // A nested class starts after the statement it is in.
        let is_nested = parser_ret
            .program
            .body
            .binary_search_by_key(&site.stmt_start, |stmt| stmt.span().start)
            .is_err();
        let scope = JitDecoratorScope {
            bindings: is_nested.then_some(&bindings as &dyn FileBindings),
            ..scope
        };
        let angular = find_angular_decorator(class, &import_map, &string_consts, scope);
        // A class exported from a namespace becomes `let X = class X` with an
        // `NS.X = X`. When the body declares a value named `NS` too
        // (`namespace N { export class N {} }`), TypeScript exports through
        // its renamed parameter instead (`N_1.N = N`). The placeholder becomes
        // that parameter once `strip_typescript` lowers the namespace.
        let namespace = match site.namespace {
            Some(namespace) if namespace_name_is_shadowed(bindings.scoping(), namespace) => Some(
                namespace_param_placeholder
                    .get_or_insert_with(|| jit_placeholder_name(source, "__ngNamespace"))
                    .clone(),
            ),
            Some(namespace) => Some(namespace.id.name.to_string()),
            None => None,
        };

        // A nameless class (only possible as `export default`) still gets
        // downleveled upstream; synthesize a name like TypeScript's `default_N`.
        let class_name = class.id.as_ref().map_or_else(
            || {
                synthetic_default_name(
                    taken_names.get_or_insert_with(|| top_level_binding_names(&parser_ret.program)),
                )
            },
            |id| id.name.to_string(),
        );

        // Version gating: the `@Service` decorator requires Angular v22+, where the
        // runtime JIT facade gained `compileService`/`ɵɵdefineService`. When targeting an
        // older version, surface the gap and leave the decorator unchanged (pass-through)
        // so the JIT downlevel pipeline doesn't emit metadata the runtime can't consume.
        // When the version is unknown, assume support (matches the `map_or(true, …)` pattern).
        if let Some((AngularDecoratorKind::Service, decorator)) = &angular
            && !options.angular_version.map_or(true, |v| v.supports_service_decorator())
        {
            result.diagnostics.push(service_version_error(&class_name, decorator));
            continue;
        }

        let mut info = collect_jit_class_info(
            allocator,
            source,
            class,
            class_name,
            site.stmt_start,
            site.is_exported,
            site.is_default_export,
            angular.map(|(kind, decorator)| (decorator, kind)),
            &mut resource_counter,
            &mut resource_imports,
            &string_consts,
            core_namespace.as_str(),
            angular.is_some_and(|(kind, _)| initializer_apis_are_lowered(class, kind))
                && !synthesized_class_spans
                    .iter()
                    .any(|outer| outer.start <= class.span.start && class.span.end <= outer.end),
            scope,
        );

        // Without an Angular class decorator, ngtsc leaves a class that gets
        // neither `ctorParameters` nor `propDecorators`, and loses no
        // decorator, unchanged, and TypeScript lowers its decorators. In a
        // file with no other class, the transform that strips the types does
        // that.
        let is_changed = angular.is_some()
            || info.ctor_params.is_some()
            || !info.member_decorators.is_empty()
            || !info.dropped_decorators.is_empty();
        has_changed_class |= is_changed;
        if !is_changed
            && info.all_class_decorator_texts.is_empty()
            && info.non_angular_member_decorators.is_empty()
            && info.param_decorator_texts.is_empty()
        {
            continue;
        }
        info.namespace = namespace;
        result.diagnostics.extend(run_time_error(class, &parser_ret.program, &string_consts));
        result.diagnostics.append(&mut info.initializer_api_errors);
        if info.synthesized_signal_apis {
            synthesized_class_spans.push(class.span);
        }

        if native_decorators {
            info.native_decorators = true;
        } else {
            key_temps.assign(&mut info, &parser_ret.program);
            info.self_alias = JitSelfAlias::new(
                class,
                &parser_ret.program,
                || bindings.scoping(),
                &string_consts,
                &mut key_temps,
            );
        }

        result.component_count +=
            if matches!(angular, Some((AngularDecoratorKind::Component, _))) { 1 } else { 0 };
        jit_classes.push(info);
        jit_class_nodes.push(class);
    }

    #[cfg(feature = "cross_file_elision")]
    if let Some(analyzer) = &cross_file_analyzer {
        result.dependencies.extend(analyzer.take_value_dependencies());
        // Most of them are in order already.
        result.dependencies.sort();
    }

    if !has_changed_class {
        // Another transform strips the types. A class here can be the base of
        // an Angular class of another file.
        let edits = inherited_constructor_edits(
            &parser_ret.program,
            &string_consts,
            options,
            path,
            #[cfg(feature = "cross_file_elision")]
            cross_file_analyzer.as_ref(),
        );
        if options.sourcemap {
            let (code, map) = apply_edits_with_sourcemap(source, edits, path);
            result.code = code;
            result.map = map;
        } else if edits.is_empty() {
            result.code = source.to_string();
        } else {
            result.code = apply_edits(source, edits);
        }
        return result;
    }

    // 4. Build edits
    let mut edits: std::vec::Vec<Edit> = std::vec::Vec::new();

    // Build the additional imports text (helpers + resource imports + Angular namespace
    // when signal-API lowering synthesized decorators that need to resolve to
    // `i0.Input`/`i0.Output`/etc. at runtime).
    let mut additional_imports = String::new();
    // `__param` lowers a parameter decorator that isn't Angular's.
    let helpers = JitHelperNames::new(&parser_ret.program);
    let helper_uses = JitHelperUses::of(&jit_classes);
    let helpers_placeholder = if native_decorators {
        // TypeScript adds its own.
        None
    } else if imports_helpers(options, path) {
        additional_imports.push_str(&helpers.tslib_import(helper_uses));
        None
    } else {
        let declarations = helpers.declarations(helper_uses);
        let placeholder = JitHelpersPlaceholder::new(source, declarations);
        edits.push(JitHelperNames::declarations_edit(
            &placeholder.statement,
            source,
            &parser_ret.program,
        ));
        Some(placeholder)
    };
    if !core_namespace_imported
        && jit_classes_need_angular_core_namespace(&jit_classes, core_namespace.as_str())
    {
        additional_imports
            .push_str(&format!("import * as {core_namespace} from \"@angular/core\";\n"));
    }
    for (import_name, specifier) in &resource_imports {
        additional_imports.push_str(&jit_resource_import(import_name, specifier));
    }

    // Insert additional imports after the last existing import
    let ns_insert_pos = find_last_import_end(&parser_ret.program.body);
    let after_imports = AfterImports::new(source, ns_insert_pos, &edits);
    edits.push(after_imports.insert(additional_imports).with_priority(10));

    // Generate the edits for each class, innermost first. A class lowered
    // inside another class's decorator moves with that decorator's text, so
    // its edits go into the text rather than in place.
    let mut class_edits: std::vec::Vec<std::vec::Vec<Edit>> =
        std::iter::repeat_with(std::vec::Vec::new).take(jit_classes.len()).collect();
    for (index, (class, jit_info)) in
        jit_class_nodes.iter().zip(jit_classes.iter_mut()).enumerate().rev()
    {
        let mut moved_spans: std::vec::Vec<Span> = std::vec::Vec::new();
        if native_decorators {
            moved_spans.extend(jit_info.replaced_decorators());
        } else {
            moved_spans.extend(class.decorators.iter().map(|decorator| decorator.span));
            super::decorator::collect_all_constructor_decorator_spans(class, &mut moved_spans);
            super::decorator::collect_all_member_decorator_spans(class, &mut moved_spans);
        }
        let mut nested: std::vec::Vec<Edit> = std::vec::Vec::new();
        // Only a class after this one in source order can be inside it.
        for inner in &mut class_edits[index + 1..] {
            let (inside, outside) = std::mem::take(inner).into_iter().partition(|edit: &Edit| {
                moved_spans.iter().any(|span| span.start <= edit.start && edit.end <= span.end)
            });
            *inner = outside;
            nested.extend::<std::vec::Vec<Edit>>(inside);
        }
        if !nested.is_empty() {
            read_jit_class_members(
                jit_info,
                source,
                class,
                &string_consts,
                core_namespace.as_str(),
                JitDecoratorScope { nested: &nested, ..scope },
            );
        }
        if native_decorators {
            jit_native_class_edits(source, class, jit_info, "", "", &mut class_edits[index]);
        } else {
            jit_class_edits(source, class, jit_info, &helpers, "", "", &mut class_edits[index]);
        }
    }
    edits.extend(class_edits.into_iter().flatten());

    if let Some(scope) = enum_reads_scope {
        #[cfg(feature = "cross_file_elision")]
        if let Some(reads) = imported_enum_reads {
            let mut exports = ImportElisionAnalyzer::default();
            exports.elide_exports(reads.dropped_exports);
            edits.extend(import_elision_edits(source, &parser_ret.program, &exports));
        }
        edits.extend(scope.finish().into_file_edits(source, &edits));
        let edited = EditedSource::new(source, edits, options.sourcemap.then_some(path));
        result.code = edited.code;
        result.map = edited.map.map(|map| map.to_json_string());
        return result;
    }

    let imports_in_dropped_decorators = super::dropped_decorators::imports_in(
        jit_classes.iter().flat_map(|class| &class.dropped_decorators),
        &parser_ret.program,
        || bindings.scoping(),
    );

    // Apply all edits
    let mut edited = EditedSource::new(source, edits, options.sourcemap.then_some(path));

    // 5. Strip TypeScript syntax from JIT output. The printer moves code
    // around, so chain its map onto the edit map.
    let mut transformer_diagnostics = std::vec::Vec::new();
    let (code, codegen_map) = strip_typescript(
        allocator,
        path,
        &edited.code,
        options.sourcemap,
        namespace_param_placeholder.as_deref(),
        imported_enum_reads.as_ref(),
        |local| {
            #[cfg(feature = "cross_file_elision")]
            if let (Some(reads), Some(analyzer)) = (&imported_enum_reads, &cross_file_analyzer) {
                return reads.dropped_imports.contains(local)
                    || reads.is_valueless(analyzer, path, local)
                    || reads.names_const_enum(analyzer, path, local);
            }
            let _ = local;
            false
        },
        &imports_in_dropped_decorators,
        &JitCompilerOptions {
            use_define: uses_define_for_class_fields(options, path),
            #[cfg(feature = "cross_file_elision")]
            verbatim_module_syntax: cross_file_analyzer
                .as_ref()
                .is_some_and(CrossFileAnalyzer::verbatim_module_syntax),
            #[cfg(not(feature = "cross_file_elision"))]
            verbatim_module_syntax: false,
        },
        &mut transformer_diagnostics,
    );
    // Both maps count lines in the edited source the same way, as a JS engine
    // does, so their positions line up as they are.
    let mut map = match (edited.map.take(), codegen_map) {
        (Some(edit_map), Some(codegen_map)) => Some(codegen_map.compose(edit_map)),
        (edit_map, _) => edit_map,
    };
    result.code = code;
    if let Some(placeholder) = &helpers_placeholder {
        placeholder.replace(&mut result.code, map.as_mut());
    }
    result.map = map.map(|map| map.to_json_string());
    // Vite's transform of AOT output fails the build with these.
    for mut diagnostic in transformer_diagnostics {
        for label in &mut diagnostic.labels {
            let span = label.span();
            let start = edited.source_offset(span.start);
            let end = edited.source_offset(span.end).max(start);
            let text = label.label().map(str::to_string);
            *label = LabeledSpan::new_with_span(text, Span::new(start, end));
        }
        result.diagnostics.push(diagnostic.with_severity(oxc_diagnostics::Severity::Error));
    }

    // The printer above writes the resource specifiers as raw text; the Angular
    // CLI's TypeScript printer escapes text outside ASCII in them.
    // This rewrites one whole import line the compiler added, keeping the line
    // count, so the map stays right: nothing on that line maps to the source.
    for (import_name, specifier) in &resource_imports {
        if specifier.is_ascii() {
            continue;
        }
        let printed = format!("import {import_name} from \"{specifier}\";\n");
        if let Some(start) = result.code.find(&printed) {
            result.code.replace_range(
                start..start + printed.len(),
                &jit_resource_import(import_name, specifier),
            );
        }
    }

    result
}

/// Transform an Angular TypeScript file.
///
/// This function:
/// 1. Parses the TypeScript file using oxc_parser
/// 2. Finds all @Component decorated classes
/// 3. Extracts and compiles templates
/// 4. Generates HMR code if enabled
/// 5. Returns the transformed code
///
/// # Arguments
///
/// * `allocator` - Memory allocator for AST nodes
/// * `path` - File path (used for error messages and HMR IDs)
/// * `source` - Source code content
/// * `options` - Transformation options
/// * `resolved_resources` - Pre-resolved external templates and styles
///
/// # Returns
///
/// A `TransformResult` containing the transformed code and metadata.
pub fn transform_angular_file(
    allocator: &Allocator,
    path: &str,
    source: &str,
    options: Option<&TransformOptions>,
    resolved_resources: Option<&ResolvedResources>,
) -> TransformResult {
    let default_options = TransformOptions::default();
    let options = options.unwrap_or(&default_options);
    // JIT mode uses a completely different code path
    let mut result = if options.jit {
        transform_angular_file_jit(allocator, path, source, options)
    } else {
        let failed = std::rc::Rc::default();
        let resources = resolved_resources;
        transform_angular_file_aot(allocator, path, source, options, resources, None, failed)
    };
    add_guide_links(&mut result.diagnostics, options.angular_version);
    result
}

/// [`transform_angular_file`] when `options.jit` is off. With `update`, only the class it is for
/// compiles, the way the file does: its update function reads what the running component passes.
/// `failed` are the classes a first pass found an error in the decorators of.
fn transform_angular_file_aot(
    allocator: &Allocator,
    path: &str,
    source: &str,
    options: &TransformOptions,
    resolved_resources: Option<&ResolvedResources>,
    mut update: Option<&mut HmrUpdateCompile<'_>>,
    failed: std::rc::Rc<FailedClasses>,
) -> TransformResult {
    let mut result = TransformResult::new();
    if !source_fits(source) {
        result.diagnostics.push(too_deep_source());
        return result;
    }

    // 1. Parse the TypeScript file
    let source_type = SourceType::from_path(path).unwrap_or_default();
    let parser_ret = Parser::new(allocator, source, source_type).parse();

    // Collect parse errors
    let parsed_cleanly = parser_ret.diagnostics.is_empty();
    if !parsed_cleanly {
        for error in parser_ret.diagnostics {
            let labels = error.labels.iter().cloned();
            result.diagnostics.push(OxcDiagnostic::error(error.to_string()).with_labels(labels));
        }
        if update.is_some() {
            return result;
        }
        // Still continue to try to generate output for partial results
    }

    // One semantic model of the source program, shared by import elision,
    // the initializer-API validation and the TDZ hoist below. The program is
    // never mutated after parsing (edits are applied to the source text), so
    // it stays valid for all three. Only the validation reads the node store,
    // so build it only when that rule will run.
    //
    // Semantic builder errors (redeclarations, etc.) are intentionally
    // dropped: the parser already captured syntax errors into
    // `result.diagnostics` above, and Semantic-level diagnostics aren't
    // actionable for these passes — we treat the input as best-effort and
    // rely on the host build to surface genuine errors. The JIT path (see
    // `transform_angular_file_jit`) follows the same convention.
    // Enum evaluation gives the members of the file's ambient `const enum`s,
    // whose reads are inlined below (`ambient_enum_reads`).
    //
    // An HMR update reports none of the file's errors: its transform does.
    let validates_initializers = update.is_none();
    let semantic = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(
            validates_initializers
                && crate::validation::initializer_api_usage_needs_semantic(&parser_ret.program),
        )
        .with_enum_eval(source.contains("enum"))
        .build(&parser_ret.program)
        .semantic;

    // The classes declared in a function body or block too: ngtsc compiles
    // them.
    let (declared_classes, has_type_keys) = crate::util::classes_and_type_keys(&parser_ret.program);

    // The class an HMR update is of.
    #[cfg(feature = "cross_file_elision")]
    let update_class = update.as_ref().and_then(|update| {
        let mut found = declared_classes
            .iter()
            .map(|site| site.class)
            .filter(|class| class.id.as_ref().is_some_and(|id| id.name == update.class_name));
        found.next().filter(|_| found.next().is_none())
    });

    // Run import elision analysis on the original program.
    // This identifies type-only imports that can be removed.
    // Must run BEFORE transformation to capture correct type vs value references.
    // `ɵsetClassMetadata` names ctor-param decorators (`{type: Optional}`),
    // `@Inject` tokens (`args: [TOKEN]`) and member decorators (`{type: Input}`)
    // by their imported names, so those imports must stay whenever metadata
    // will be emitted (ngtsc keeps them too).
    let import_elision = ImportElisionAnalyzer::analyze_with_semantic(
        &parser_ret.program,
        &semantic,
        &declared_classes,
        has_type_keys,
        options.emit_class_metadata && !options.advanced_optimizations,
    );

    // Collect class definitions by the class's span (classes nested in
    // different functions may share a name).
    // The external_declarations are things like _c0 constants and child view functions that
    // go outside the class.
    // (property_assignments, decls_before_class, decls_after_class)
    let mut class_definitions: HashMap<Span, (EmittedCode, EmittedCode, EmittedCode)> =
        HashMap::new();
    // The templates of `templateUrl`s, for the source map.
    let mut map_files = MapFiles::default();
    if options.sourcemap {
        map_files.class_names = Some(Rc::new(class_names(semantic.scoping())));
    }
    let emitter = ClassEmitter(
        JsEmitter::new()
            .for_version(options.angular_version)
            .with_marks(options.sourcemap)
            .with_class_names(map_files.class_names.as_ref()),
    );
    let mut decorator_spans_to_remove: Vec<Span> = Vec::new();
    // Collect class positions from original AST for edit-based output.
    // (class span, class_body_end)
    let mut class_positions: Vec<(Span, u32)> = Vec::new();
    // Statements that run once the whole file has, when every class it
    // declares exists.
    #[cfg_attr(not(feature = "cross_file_elision"), allow(unused_mut))]
    let mut decls_at_end = String::new();
    // The NgModules whose components may all list their dependencies, and the components that do
    // not.
    #[cfg(feature = "cross_file_elision")]
    let mut static_modules: Vec<StaticModule> = Vec::new();
    #[cfg(feature = "cross_file_elision")]
    let mut runtime_components: Vec<String> = Vec::new();
    // The compiled classes of a `namespace` body or `case` clause: ngtsc adds
    // no statement after them there.
    let mut without_statements: rustc_hash::FxHashSet<Span> = rustc_hash::FxHashSet::default();

    // Classes that opted out of AOT via `jit: true` in their decorator
    // metadata: downleveled like JIT-mode classes (no Ivy definitions) while
    // the rest of the file still compiles AOT. Mirrors ngtsc's
    // `jitDeclarationRegistry` + `angularJitApplicationTransform` wiring.
    let mut jit_classes: std::vec::Vec<JitClassInfo> = std::vec::Vec::new();
    let mut jit_edits: std::vec::Vec<Edit> = std::vec::Vec::new();
    let mut jit_resource_counter: u32 = 0;
    let mut jit_resource_imports: std::vec::Vec<(String, String)> = std::vec::Vec::new();
    // Computed below alongside the file-level namespace registry; the name
    // synthesized propDecorators use to reference `@angular/core`
    // (`i0.Input`). Defaults to the same name the registry picks for
    // `@angular/core`, so jit-forced classes and AOT definitions agree on
    // the namespace when a file mixes both.
    let mut jit_core_namespace: Option<(Ident, bool)>;
    // Lazily collected once a nameless jit-forced class needs a name
    // (top-level bindings + synthesized names).
    let mut taken_names: Option<rustc_hash::FxHashSet<String>> = None;
    // What an HMR update function can be passed, collected for the first component.
    let mut file_top_level_names: Option<rustc_hash::FxHashSet<&str>> = None;
    let mut jit_key_temps = JitKeyTemps::default();
    // The local names of TypeScript's helpers, chosen once a jit-forced class is
    // lowered.
    let mut jit_helpers: Option<JitHelperNames> = None;
    // Set when a jit-forced class also carries @Injectable: the emitted
    // ɵfac/ɵprov reference `i0`, so the registry's `import * as i0` must be
    // emitted even when no AOT-compiled class exists.
    let mut jit_emitted_i0_statics = false;
    // Import elision must keep symbols referenced by the downleveled output
    // (ctorParameters types/decorators, __param entries) even though their
    // source positions look elidable; accumulated here for the elision pass.
    let mut import_elision_mut = import_elision;
    // How many times the file's components name each import in
    // `@Component.deferredImports` and load it with a dynamic `import()`.
    let mut explicitly_deferred_imports: FxHashMap<String, usize> = FxHashMap::default();

    // File-level namespace registry to collect all module imports.
    //
    // Like ngtsc's AOT `ImportManager`
    // (`presetImportManagerForceNamespaceImports`): existing
    // `import * as ns from "@angular/core"` is never reused — a fresh alias
    // is minted and renamed (`i0` → `i0_1`, ...) until it no longer
    // collides with any identifier in the file — otherwise the emitted
    // `import * as i0` would redeclare a user binding of the same name.
    let file_used_names = file_identifiers(&parser_ret.program, options.angular_version);
    let mut file_namespace_registry = if update.is_some() {
        NamespaceRegistry::for_hmr_update(
            allocator,
            HmrForm::of(options.angular_version).unwrap_or_default(),
        )
    } else {
        NamespaceRegistry::with_file_scope(allocator, None, Some(file_used_names.clone()))
    };
    jit_core_namespace = Some((file_namespace_registry.angular_core_ns(), false));
    // The `.d.ts` has its own registry, like upstream's second ImportManager
    // (`IvyDeclarationDtsTransform`, declaration.ts:96-98): its `iN` are
    // numbered by first use in the `.d.ts`, and a class reference there
    // never adds an import to the JS. It dedupes against the ORIGINAL
    // file's `SourceFile.identifiers` too (declaration.ts:160; the dts
    // transform receives `original.getSourceFile()`), so its `i0` is the
    // same as the JS one.
    let mut dts_namespace_registry =
        NamespaceRegistry::with_file_scope(allocator, None, Some(file_used_names));
    let dts_core_namespace = dts_namespace_registry.angular_core_ns();
    let prov_type = dts::ProvType::of(options.angular_version);

    // Shared constant pool index across all components in this file.
    // This ensures constant names (_c0, _c1, etc.) don't conflict when
    // multiple components are compiled in the same file.
    // TypeScript Angular uses ONE file-level constant pool; we simulate this
    // by tracking the next index and passing it to each component.
    let mut shared_pool_index: u32 = 0;
    // Likewise, the literals the file's components pooled so far, and the
    // components whose ɵcmp has a long style inline that a later component
    // may share: (class span, ɵcmp, its emitted text).
    let mut shared_pool = SharedPool::default();
    let mut class_lines = ClassLines::new(source);
    let lines = LineIndex::of_file(source);
    let mut inline_style_cmps: Vec<InlineStyleCmp<'_>> = Vec::new();

    // The components compiled for HMR, whose templates and styles the HMR
    // fingerprint leaves out.
    let mut hmr_components: Vec<HmrComponent> = Vec::new();

    // One analyzer serves both cross-file features: the type-only scan for
    // import elision and, when resolve_imported_values is on, the resolver the
    // decorator evaluator reads imported bindings through. It's declared
    // before `string_consts` so the resolver borrowed by it drops first.
    #[cfg(feature = "cross_file_elision")]
    let cross_file_analyzer: Option<CrossFileAnalyzer> =
        if options.cross_file_elision || options.resolve_imported_values {
            new_cross_file_analyzer(path, options)
        } else {
            None
        };

    // When cross_file_elision is enabled, collect type-only information for each import
    // by checking if the exported symbol is an interface or type alias. This is separate
    // from barrel resolution to avoid changing namespace import paths.
    #[cfg(feature = "cross_file_elision")]
    let cross_file_type_only: FxHashMap<String, bool> = if options.cross_file_elision
        && let Some(analyzer) = &cross_file_analyzer
    {
        let file_path = std::path::Path::new(path);
        let mut type_only: FxHashMap<String, bool> = FxHashMap::default();

        for stmt in &parser_ret.program.body {
            let Statement::ImportDeclaration(import_decl) = stmt else {
                continue;
            };

            // A source with a lone surrogate (`'\uD800'`) can't be resolved.
            let Some(source) = import_decl.source.value.as_str() else {
                continue;
            };
            let Some(specifiers) = &import_decl.specifiers else {
                continue;
            };

            for specifier in specifiers {
                if let ImportDeclarationSpecifier::ImportSpecifier(spec) = specifier {
                    let local_name = spec.local.name.as_str();
                    let imported_name = spec.imported.name().as_str();

                    // Check if this import is type-only using the original import path.
                    // Resolves the file and checks if the exported symbol is an interface
                    // or type alias. Unresolvable imports return false (conservative).
                    // A class behind an `export type` is still the token of a
                    // constructor parameter for ngtsc.
                    if analyzer.is_type_only_import(source, imported_name, file_path)
                        && !matches!(
                            analyzer.export_end(source, &[imported_name], file_path),
                            (super::cross_file_elision::PathEnd::Value, _)
                        )
                    {
                        type_only.insert(local_name.to_string(), true);
                    }
                }
            }
        }

        type_only
    } else {
        FxHashMap::default()
    };

    // Build import map from import declarations using ORIGINAL import paths.
    // Only externally-provided resolved_imports (e.g., for host directives) override paths.
    // Barrel-resolved paths are NOT used here to avoid changing namespace import paths
    // from what Angular's compiler would produce.
    #[cfg(not(feature = "cross_file_elision"))]
    let import_map =
        build_import_map(allocator, &parser_ret.program.body, options.resolved_imports.as_ref());

    // Collect file-scope string consts so decorator metadata can resolve identifier
    // references (e.g. `host: { [ATTR_NAME]: '' }`) the same way the official
    // Angular compiler does. `resolve_imported_values` teaches the evaluator
    // to read imported bindings the way ngtsc's checker does.
    let string_consts = collect_string_consts(allocator, &parser_ret.program);
    #[cfg(feature = "cross_file_elision")]
    let iterator_value = iterator_has_value(options, path);
    #[cfg(feature = "cross_file_elision")]
    let string_consts =
        with_imported_values(string_consts, cross_file_analyzer.as_ref(), path, options)
            .with_iterator_value(iterator_value);
    let string_consts = string_consts
        .with_angular_version(options.angular_version)
        .with_dts(update.is_none())
        .with_path(allocator.alloc_str(path))
        .with_failed_classes(std::rc::Rc::clone(&failed));

    // ngtsc's source-file rules (validation/): initializer APIs used outside a
    // class member initializer (UNSUPPORTED_INITIALIZER_API_USAGE), and required
    // ones read too early (FORBIDDEN_REQUIRED_INITIALIZER_INVOCATION).
    if validates_initializers {
        result.diagnostics.extend(crate::validation::initializer_api_usage_errors_with_semantic(
            &parser_ret.program,
            &string_consts,
            &semantic,
            options.angular_version,
        ));
    }

    // Partial mode reads the lists of any name.
    #[cfg(feature = "cross_file_elision")]
    if update.is_none()
        && options.compilation_mode == crate::CompilationMode::Full
        && let Some(analyzer) = &cross_file_analyzer
    {
        let has_class = |list: &crate::directive::Value<'_>| {
            let standalone = options.implicit_standalone();
            let classes = analyzer.imported_classes(Path::new(path), source, list, standalone);
            classes.iter().any(|class| !matches!(class.kind, ImportedKind::Undecorated))
        };
        result.diagnostics.extend(unread_list_warnings(
            &parser_ret.program,
            &string_consts,
            has_class,
        ));
    }

    #[cfg(feature = "cross_file_elision")]
    let mut import_map =
        build_import_map(allocator, &parser_ret.program.body, options.resolved_imports.as_ref());

    // Apply cross-file type-only information to the import_map.
    // This marks imports that resolve to interfaces or type aliases as type-only,
    // even when they don't use `import type` syntax. This is needed because many
    // codebases import interfaces with regular `import { X }` syntax, and without
    // a TypeScript type checker we cannot otherwise distinguish interfaces from classes.
    #[cfg(feature = "cross_file_elision")]
    for (name, is_type_only) in &cross_file_type_only {
        if let Some(info) = import_map.get_mut(&Ident::from(name.as_str())) {
            if *is_type_only {
                info.is_type_only = true;
            }
        }
    }

    // A constructor parameter type that starts at an import and ends at a
    // `const enum`, interface or type alias where it is declared: class
    // metadata writes `type: undefined` for it, like ngtsc's full and partial
    // `typeToValue`, and an interface or type alias is no DI token (NG2003,
    // `ɵɵinvalidFactory`). Gated like the other cross-file reads of
    // `resolve_imported_values`, and only the types a constructor parameter
    // uses are looked up.
    #[cfg(feature = "cross_file_elision")]
    let string_consts = match &cross_file_analyzer {
        Some(analyzer) if options.resolve_imported_values => {
            let ends = imported_type_ends(
                &declared_classes,
                &mut import_map,
                analyzer,
                path,
                options
                    .angular_version
                    .is_some_and(|version| version.reuses_constructor_type_imports())
                    .then(|| semantic.scoping()),
            );
            ends.record(string_consts)
        }
        _ => string_consts,
    };
    // For the `jit: true` classes.
    #[cfg(feature = "cross_file_elision")]
    let decorator_metadata = DecoratorMetadata::new(
        semantic.scoping(),
        &string_consts,
        cross_file_analyzer.as_ref(),
        path,
        strict_by_default(options),
    );
    // With `verbatimModuleSyntax`, imports used only in types stay.
    #[cfg(feature = "cross_file_elision")]
    let verbatim_module_syntax =
        cross_file_analyzer.as_ref().is_some_and(CrossFileAnalyzer::verbatim_module_syntax);
    #[cfg(feature = "cross_file_elision")]
    if verbatim_module_syntax {
        import_elision_mut.keep_type_uses();
    } else if let Some(analyzer) = &cross_file_analyzer
        // An update has no imports to keep. The next step reads the others.
        && (update.is_none() || import_elision_mut.keeps_ctor_types())
        && let Some(strict_null_checks) =
            analyzer.emits_decorator_metadata(strict_by_default(options))
    {
        import_elision_mut.keep_decorator_metadata_types(
            &parser_ret.program,
            semantic.scoping(),
            strict_null_checks,
            |source, name| {
                use super::cross_file_elision::PathEnd;
                let (end, type_only) =
                    analyzer.export_end(source, &[name], std::path::Path::new(path));
                !type_only && matches!(end, PathEnd::Value | PathEnd::Unknown)
            },
        );
    }
    // A default import kept only for such a `type:` is not needed now.
    #[cfg(feature = "cross_file_elision")]
    import_elision_mut.release_const_enum_ctor_types(
        &parser_ret.program,
        &string_consts,
        options.emit_class_metadata && !options.advanced_optimizations,
    );
    #[cfg(feature = "cross_file_elision")]
    import_elision_mut.keep_reused_ctor_types(
        &parser_ret.program,
        &string_consts,
        options.emit_class_metadata && !options.advanced_optimizations,
    );

    // ngtsc's implicit signal `debugName` transform: `signal(0)` and the
    // other signal APIs get an ngDevMode `debugName` argument named after the
    // binding they initialize. ngtsc adds it to the `before` emit transforms
    // in full and partial compilation, for every emitted file, whether or not
    // it has an Angular decorator. It runs on the emitted nodes, so the
    // decorator arguments printed again below (`ɵcmp`, `ɵsetClassMetadata`,
    // a JIT `__decorate`) are named too: their slices of the source take the
    // edits through this scope.
    let unnamed_fields =
        if options.angular_version.is_some_and(|v| v.jit_signal_inputs_have_transform()) {
            jit_signal_input_fields(&parser_ret.program, &string_consts)
        } else {
            Default::default()
        };
    let mut debug_names = signal_debug_name::collect_signal_debug_names(
        &parser_ret.program,
        source,
        semantic.scoping(),
        &unnamed_fields,
        options.angular_version,
    );
    // A read of the file's own ambient `const enum` (`NS.E.K`, `G.A` of a
    // `declare global` block, `E.K` of a `declare const enum`) is inlined like
    // TypeScript does (`5 /* NS.E.K */`): nothing defines it at runtime.
    // An `import T2 = T` alias whose reads were all inlined goes, as
    // TypeScript drops it: `var T2 = T` would throw for an ambient `T`.
    let (local_reads, unused_aliases) =
        super::ambient_enum_reads::collect_local_reads(&parser_ret.program, semantic.scoping());
    for site in local_reads {
        let text = super::ambient_enum_reads::inlined_text(&site, source);
        debug_names.add_inlined_read(site.span, text, site.value);
    }
    for span in unused_aliases {
        debug_names.add_removed_statement(span);
    }
    // With `resolve_imported_values`, a read of another file's ambient
    // `const enum` (`D.X`) is inlined too: the other module has no `D` at
    // runtime. Its import goes as well.
    #[cfg(feature = "cross_file_elision")]
    let mut imported_enum_reads = match &cross_file_analyzer {
        Some(analyzer) if options.resolve_imported_values => {
            let mut reads = super::ambient_enum_reads::collect_imported_reads(
                &parser_ret.program,
                &declared_classes,
                update_class,
                semantic.scoping(),
                analyzer,
                path,
            );
            for site in std::mem::take(&mut reads.sites) {
                let text = super::ambient_enum_reads::inlined_text(&site, source);
                debug_names.add_inlined_read(site.span, text, site.value);
            }
            Some(reads)
        }
        _ => None,
    };
    // 2. Walk AST to find @Component decorated classes and extract metadata.
    // ngtsc also compiles a class declared in a function body or block: its
    // definitions stay on the class, and the constants and child template
    // functions its compile declares go to the file top level.
    super::merged_namespaces::add_namespaced_reads(
        &parser_ret.program,
        &declared_classes,
        semantic.scoping(),
        &mut debug_names,
    );
    let debug_names_scope = signal_debug_name::FileDebugNames::enter(source, debug_names);

    // The imports a `jit: true` class's downleveled output keeps live, found
    // before any class compiles so `@defer` leaves them alone whichever class
    // comes first (#313).
    for stmt in &parser_ret.program.body {
        let class = match stmt {
            Statement::ClassDeclaration(class) => class.as_ref(),
            Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(class) => class.as_ref(),
                _ => continue,
            },
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::ClassDeclaration(class) => class.as_ref(),
                _ => continue,
            },
            _ => continue,
        };
        if find_jit_forced_decorator(class, &string_consts).is_none() {
            continue;
        }

        // Identifiers used only in decorator positions (member,
        // `declare` member, and param decorators) survive in the
        // emitted __decorate / propDecorators calls, so their imports
        // must be kept — the same result TypeScript's elision
        // produces on ngtsc's rewritten AST.
        for name in collect_decorator_identifiers(class) {
            import_elision_mut.preserve(name);
        }

        // Identifiers used only in constructor parameters (types,
        // param decorators) survive in the emitted ctorParameters /
        // __param, so their imports must be kept — the same result
        // TypeScript's elision produces on ngtsc's rewritten AST.
        let mut param_idents = JitCtorParamIdentifiers::default();
        if let Some(ctor) = crate::util::find_constructor(class) {
            oxc_ast_visit::Visit::visit_formal_parameters(&mut param_idents, &ctor.value.params);
        }
        for name in param_idents.0 {
            import_elision_mut.preserve(name);
        }
    }

    // The selector of the standalone component or directive an `imports`
    // entry refers to, when cross-file analysis can read it or the class is
    // declared in this file, and whether a named import brings it in, so
    // `@defer` may lazy-load it (#313). Watched files are only reported with
    // `resolve_imported_values`, so it is required here too.
    #[cfg(feature = "cross_file_elision")]
    let import_selector =
        cross_file_analyzer.as_ref().filter(|_| options.resolve_imported_values).map(|analyzer| {
            let import_map = &import_map;
            let program = &parser_ret.program;
            let string_consts = &string_consts;
            let implicit_standalone = options.implicit_standalone();
            move |import: &ImportRef<'_>| -> Option<ImportedClass> {
                let local = import.namespace.unwrap_or(import.name);
                let Some(info) = import_map.get(&local) else {
                    return local_class(program, string_consts, import, implicit_standalone);
                };
                // `ns.Cmp` reads the module's export; ngtsc never lazy-loads it.
                let (export_name, is_imported) = match import.namespace {
                    Some(_) if info.is_named_import => return None,
                    Some(_) => (import.name.as_str(), false),
                    None if !info.is_named_import => return None,
                    None => (info.imported_name.as_deref().unwrap_or(&local), true),
                };
                if info.is_type_only {
                    return None;
                }
                let (class_use, declaration) = analyzer.standalone_directive_selector(
                    info.source_module.as_str(),
                    export_name,
                    std::path::Path::new(path),
                    implicit_standalone,
                )?;
                Some(ImportedClass { class_use, is_imported, declaration })
            }
        });
    // The scopes that the components list (#655).
    #[cfg(feature = "cross_file_elision")]
    let component_scopes = cross_file_analyzer
        .as_ref()
        .filter(|_| {
            options.resolve_imported_values
                && (options.compilation_mode.is_partial() || options.resolves_scopes())
        })
        .map(|analyzer| {
            let path = std::path::Path::new(path);
            let program = &parser_ret.program;
            let file = CompiledFile { path, program, consts: &string_consts };
            FileScopes { analyzer, file }
        });
    // Without cross-file analysis, only the classes declared in this file
    // have a selector to read: they need no other file, and are never
    // lazy-loaded.
    let local_selector = |import: &ImportRef<'_>| -> Option<ImportedClass> {
        if import_map.contains_key(&import.namespace.unwrap_or(import.name)) {
            return None;
        }
        local_class(&parser_ret.program, &string_consts, import, options.implicit_standalone())
    };
    // ngc's `DeferredSymbolTracker` sees every component of the file before
    // any compiles. The `imports` entries another component marks are found
    // the first time a decision needs them, by class span.
    #[cfg(feature = "cross_file_elision")]
    let deferrable_marks: std::cell::RefCell<FxHashMap<Span, DeferrableMarks<'_>>> =
        std::cell::RefCell::default();

    // The checks of a constructor follow an `extends` clause to a class
    // declared anywhere in the file.
    let class_decls: std::cell::OnceCell<std::vec::Vec<&oxc_ast::ast::Class<'_>>> =
        std::cell::OnceCell::new();
    // And skip a class in a namespace declared in more than one block: oxc
    // does not merge the blocks' bindings, as TypeScript does.
    let merged_namespaces = std::cell::OnceCell::new();
    let strict_scope = || StrictScope {
        scoping: semantic.scoping(),
        classes: class_decls
            .get_or_init(|| declared_classes.iter().map(|site| site.class).collect()),
        merged_namespaces: merged_namespaces.get_or_init(|| {
            crate::directive::merged_namespace_scopes(&parser_ret.program, semantic.scoping())
        }),
    };
    // HMR finds a component by `{path}@{name}`, so a name two classes of the
    // file declare (in two functions) names neither: they compile without it.
    let no_hmr_options = std::cell::OnceCell::new();
    let ambiguous_names = ambiguous_class_names(&declared_classes);
    // A class whose metadata names a binding of the functions, blocks and
    // namespaces it's nested in resolves its names from there.
    let nested_scopes = nested_scopes(
        &parser_ret.program,
        &declared_classes,
        &semantic,
        &string_consts,
        &import_map,
    );
    let file_scope = (&string_consts, &import_map);
    let consts_of = |class: &oxc_ast::ast::Class<'_>| {
        nested_scopes.of(class).map_or(file_scope.0, |scope| &scope.consts)
    };
    // The classes `compileNonExportedClasses: false` is about.
    let non_exported = if options.compile_non_exported_classes {
        FxHashSet::default()
    } else {
        non_exported_classes(&parser_ret.program, &declared_classes)
    };
    if !non_exported.is_empty() {
        for site in &declared_classes {
            let class = site.class;
            let consts = consts_of(class);
            if is_left_as_written(&non_exported, class, consts, options) {
                for name in collect_decorator_identifiers(class) {
                    import_elision_mut.preserve(name);
                }
            } else if non_exported.contains(&class.span)
                && let Some(decorator) = find_injectable_decorator(&class.decorators, Some(consts))
            {
                let mut identifiers = DecoratorIdentifiers::default();
                oxc_ast_visit::Visit::visit_decorator(&mut identifiers, decorator);
                for name in identifiers.0 {
                    import_elision_mut.preserve(name);
                }
            }
        }
    }
    let mut module_scopes: Option<ModuleScopes<'_>> = None;
    // ngtsc reads the classes of an NgModule's lists wherever they are declared.
    #[cfg(feature = "cross_file_elision")]
    let read_foreign = |entry: ListEntry<'_, '_>, list: &'static str| {
        let analyzer = cross_file_analyzer.as_ref()?;
        analyzer.module_entry(
            std::path::Path::new(path),
            source,
            entry,
            list,
            options.implicit_standalone(),
        )
    };
    #[cfg(feature = "cross_file_elision")]
    let read_foreign =
        options.resolve_imported_values.then_some(&read_foreign as ReadForeign<'_, '_>);
    #[cfg(not(feature = "cross_file_elision"))]
    let read_foreign: Option<ReadForeign<'_, '_>> = None;
    let mut found_failed = FailedClasses::default();
    let is_update = update.is_some();
    if let Some(update) = &mut update {
        // Those of the file are not the update's.
        result.diagnostics.clear();
        let mut fingerprint = super::hmr_fingerprint::hmr_fingerprint_of_classes(
            &declared_classes,
            source,
            &string_consts,
            |name| update.compiled_class_names.contains(&name),
        );
        update.same_source =
            update.source_fingerprint.is_none_or(|expected| expected == fingerprint.fingerprint);
        update.result.component_fingerprint = fingerprint
            .components
            .iter()
            .position(|name| name == update.class_name)
            .map(|index| fingerprint.component_fingerprints.swap_remove(index));
        update.result.fingerprint = Some(fingerprint.fingerprint);
    }
    for site in &declared_classes {
        let class = site.class;
        // The file has no HMR code for the others either (see `no_hmr_options`).
        if let Some(update) = &update
            && (class.id.as_ref().is_none_or(|id| id.name != update.class_name)
                || site.namespace.is_some()
                || nested_scopes.has_local_values(class)
                || ambiguous_names.contains(update.class_name))
        {
            continue;
        }
        let stmt = site.top_level;
        let stmt_start = if site.nested { class.span.start } else { stmt.span().start };
        let (string_consts, import_map) = nested_scopes.names(class, file_scope);
        // A nested `jit: true` class keeps its decorators.
        let keeps_decorators =
            site.nested && find_jit_forced_decorator(class, string_consts).is_some();
        // A class in a function or block is not in the `.d.ts`; a `namespace`
        // member is, under its dotted name: another class of the file may
        // have its name.
        let in_dts = !site.nested || site.namespace.is_some();
        let dts_entry = |mut declaration: dts::DtsDeclaration| {
            if let Some(namespace) = &site.namespace {
                declaration.class_name = format!("{namespace}.{}", declaration.class_name);
            }
            declaration
        };
        // A base imported from another file is followed where it is declared,
        // like ngtsc's program-wide `findInheritedCtor`, only where oxc reads
        // other files (`resolve_imported_values`). Otherwise such a base is not
        // checked.
        let imported_ctor = |base: crate::directive::ImportedBase| {
            #[cfg(feature = "cross_file_elision")]
            if options.resolve_imported_values
                && let Some(analyzer) = &cross_file_analyzer
            {
                return analyzer.imported_ctor(
                    std::path::Path::new(path),
                    &base,
                    options.strict_injection_parameters.then_some(iterator_value),
                );
            }
            let _ = base;
            None
        };
        // The type of the first parameter of a function of another file, for
        // the `.d.ts`. It is only read where oxc reads other files; without
        // that it is `unknown`, as in ngtsc's local compilation. Packages are
        // only read for declarations that are written.
        let dts_transform_param =
            |module: &str, export: &str, type_ref: &mut dyn FnMut(&str, &str) -> String| {
                #[cfg(feature = "cross_file_elision")]
                if options.resolve_imported_values
                    && let Some(analyzer) = &cross_file_analyzer
                {
                    return analyzer.imported_transform_type(
                        std::path::Path::new(path),
                        module,
                        export,
                        dts_core_namespace.as_str(),
                        options.declaration
                            || options.compilation_mode == crate::CompilationMode::Partial,
                        type_ref,
                    );
                }
                let _ = (module, export, type_ref);
                None
            };
        let inherited_ctor = || {
            let full = Some((import_map, strict_scope()));
            inherited_ctor(class, CtorScope { consts: string_consts, full }, &imported_ctor)
        };
        // ngtsc's @Injectable handler checks the constructor on its own,
        // whatever the class's other decorators do (a @Service conflict,
        // `jit: true`, a nested class kept as is), and the component, directive
        // and injectable handlers check an inherited one (NG2006, NG2016).
        // `injectable_only` for a class oxc keeps as is, and one whose component
        // or directive metadata has an error: ngtsc doesn't resolve it.
        let ctor_errors = |injectable_only: bool| {
            let strict = options.strict_injection_parameters;
            let mut errors = inherited_ctor_errors(
                class,
                string_consts,
                strict,
                injectable_only,
                inherited_ctor,
            );
            if strict && param_decorator_errors(class, string_consts).is_empty() {
                errors.extend(injectable_param_token_error(
                    class,
                    import_map,
                    string_consts,
                    strict_scope(),
                ));
            }
            errors
        };
        if !keeps_decorators {
            if !site.takes_statements() {
                without_statements.insert(class.span);
            }

            result.diagnostics.extend(undecorated_class_error(class, string_consts));

            // ngtsc compiles a class with two of `@Component`, `@Directive`,
            // `@Pipe` and `@NgModule` to nothing, whatever they say.
            let primary = match primary_decorator(class, string_consts) {
                Ok(primary) => primary,
                Err(error) => {
                    result.diagnostics.push(error);
                    found_failed.primary.insert(class.span);
                    found_failed.injectable.insert(class.span);
                    continue;
                }
            };

            // `@Service` (Angular v22+) has its own handler too. Its errors are
            // reported before the primary decorator's branches dispatch, which
            // would compile the class and leave `@Service` out.
            let service_decorator = find_service_decorator(class, string_consts);
            if let Some(decorator) = service_decorator {
                // Version gate: v22+ runtime introduced ɵɵdefineService. Unknown
                // version defaults to "supports" (matches the JIT-side gate).
                let error = if options
                    .angular_version
                    .is_some_and(|v| !v.supports_service_decorator())
                    && primary.is_none()
                    && find_injectable_decorator(&class.decorators, Some(string_consts)).is_none()
                {
                    let name = class.id.as_ref().map_or("", |id| id.name.as_str());
                    Some(service_version_error(name, decorator))
                } else {
                    service_error(class, decorator, string_consts, inherited_ctor)
                };
                if let Some(error) = error {
                    result.diagnostics.push(error);
                    result.diagnostics.extend(ctor_errors(false));
                    continue;
                }
            }

            // `jit: true` in the decorator opts the class out of AOT
            // compilation. ngtsc registers it in `jitDeclarationRegistry`,
            // produces no analysis (no ɵcmp/ɵdir/ɵmod/ɵfac/setClassMetadata)
            // and downlevels the decorators through the JIT transform
            // (compiler.ts:848-870). Same here: the class is lowered like a
            // JIT-mode class while the rest of the file still compiles AOT.
            if let Some((jit_kind, jit_decorator)) = find_jit_forced_decorator(class, string_consts)
            {
                let core_namespace = jit_core_namespace
                    .get_or_insert_with(|| {
                        jit_angular_core_namespace(
                            &parser_ret.program,
                            allocator,
                            options.angular_version,
                        )
                    })
                    .0;
                let (is_exported, is_default_export) = match stmt {
                    Statement::ExportDeclaration(_) => (true, false),
                    Statement::ExportDefaultDeclaration(_) => (false, true),
                    _ => (false, false),
                };
                // A nameless class (`export default class {}`) has no
                // decorator-name requirement upstream either; it gets a
                // synthesized name like TypeScript's `default_N`.
                let jit_class_name =
                    class.id.as_ref().map_or_else(
                        || {
                            synthetic_default_name(taken_names.get_or_insert_with(|| {
                                top_level_binding_names(&parser_ret.program)
                            }))
                        },
                        |id| id.name.to_string(),
                    );
                let mut info = collect_jit_class_info(
                    allocator,
                    source,
                    class,
                    jit_class_name,
                    stmt_start,
                    is_exported,
                    is_default_export,
                    Some((jit_decorator, jit_kind)),
                    &mut jit_resource_counter,
                    &mut jit_resource_imports,
                    string_consts,
                    core_namespace.as_str(),
                    initializer_apis_are_lowered(class, jit_kind),
                    JitDecoratorScope {
                        angular_version: options.angular_version,
                        #[cfg(feature = "cross_file_elision")]
                        metadata: decorator_metadata
                            .as_ref()
                            .map(|types| types as &dyn TypeMetadata),
                        ..Default::default()
                    },
                );
                result.diagnostics.append(&mut info.initializer_api_errors);
                info.native_decorators = !has_experimental_decorators(options, path) && {
                    let scope = JitDecoratorScope {
                        bindings: Some(&semantic as &dyn FileBindings),
                        ..Default::default()
                    };
                    let mut decorators = OtherDecorators::new(string_consts, scope);
                    oxc_ast_visit::Visit::visit_class(&mut decorators, class);
                    decorators.found
                };
                if !info.native_decorators {
                    jit_key_temps.assign(&mut info, &parser_ret.program);
                    info.self_alias = JitSelfAlias::new(
                        class,
                        &parser_ret.program,
                        || semantic.scoping(),
                        string_consts,
                        &mut jit_key_temps,
                    );
                }

                // A co-located @Injectable still compiles: upstream's
                // InjectableHandler runs independently of the jitForced
                // short-circuit, so the class keeps its ɵfac/ɵprov (and
                // setClassMetadata) alongside the downleveled decorators,
                // and still checks its constructor under
                // `strictInjectionParameters`.
                result.diagnostics.extend(ctor_errors(false));
                let mut extra_statics = String::new();
                let mut after_class_extra = String::new();
                if let Some(mut injectable_metadata) = compiled_injectable_metadata(
                    &non_exported,
                    allocator,
                    class,
                    source,
                    string_consts,
                ) {
                    // Same namespace resolution the standalone-@Injectable
                    // branch applies to factory deps.
                    if let Some(ref mut deps) = injectable_metadata.deps {
                        resolve_factory_dep_namespaces(
                            &allocator,
                            deps,
                            class,
                            string_consts,
                            import_map,
                            &mut file_namespace_registry,
                        );
                    }
                    if let Some(inj_def) = generate_injectable_definition_from_decorator(
                        &allocator,
                        file_namespace_registry.angular_core_ns().as_str(),
                        &injectable_metadata,
                        options.compilation_mode,
                        options.angular_version,
                    ) {
                        jit_emitted_i0_statics = true;
                        let js_emitter = JsEmitter::new().for_version(options.angular_version);
                        extra_statics = format!(
                            "static ɵfac = {};\nstatic ɵprov = {};",
                            js_emitter.emit_expression(&inj_def.fac_definition),
                            js_emitter.emit_expression(&inj_def.prov_definition)
                        );
                        let type_argument_count =
                            class.type_parameters.as_ref().map_or(0, |tp| tp.params.len() as u32);
                        result.dts_declarations.push(dts::generate_injectable_dts(
                            dts_core_namespace.as_str(),
                            &injectable_metadata,
                            type_argument_count,
                            prov_type,
                        ));
                        // `build_set_class_metadata_decls` lists every
                        // @angular/core class decorator itself, so the
                        // metadata covers the injectable alongside the
                        // jit-forced decorator.
                        after_class_extra = build_set_class_metadata_decls(
                            &allocator,
                            class,
                            &info.class_name,
                            options,
                            source,
                            string_consts,
                            import_map,
                            &mut file_namespace_registry,
                            &emitter,
                        )
                        .code;
                    }
                }

                if info.native_decorators {
                    jit_native_class_edits(
                        source,
                        class,
                        &info,
                        &extra_statics,
                        &after_class_extra,
                        &mut jit_edits,
                    );
                } else {
                    jit_class_edits(
                        source,
                        class,
                        &info,
                        jit_helpers.get_or_insert_with(|| JitHelperNames::new(&parser_ret.program)),
                        &extra_statics,
                        &after_class_extra,
                        &mut jit_edits,
                    );
                }
                jit_classes.push(info);
                continue;
            }

            // Compute implicit_standalone based on Angular version
            let implicit_standalone = options.implicit_standalone();

            // Whether an error ends ngtsc's analysis of the class, as its first
            // error does.
            let mut stops = true;
            let mut local_imports = LocalImports::default();
            let mut resolved = DeferredScope::default();
            let mut module_errors = std::vec::Vec::new();
            // An NgModule is resolved with those of its errors ngtsc doesn't throw.
            let mut is_analyzed = false;
            // Whether an error leaves ngtsc without metadata of the primary
            // decorator, and of the `@Injectable`.
            let mut primary_failed = primary.is_some();
            let errors_before = result.diagnostics.len();
            let argument_errors: std::vec::Vec<_> = match primary {
                Some(("Component" | "Directive", decorator)) => {
                    directive_argument_error(decorator).into_iter().collect()
                }
                Some(("Pipe", decorator)) => {
                    pipe_error(decorator, string_consts).into_iter().collect()
                }
                Some((_, decorator)) => {
                    let is_standalone =
                        |class| is_standalone_component(class, string_consts, implicit_standalone);
                    match ng_module_errors(
                        class,
                        decorator,
                        string_consts,
                        is_standalone,
                        read_foreign,
                    ) {
                        Ok((errors, _)) => {
                            module_errors = errors;
                            std::vec::Vec::new()
                        }
                        Err(errors) => errors,
                    }
                }
                None => std::vec::Vec::new(),
            };
            // The `@Injectable` handler reads the class on its own.
            let injectable_decorator =
                find_injectable_decorator(&class.decorators, Some(string_consts));
            let injectable_error =
                injectable_decorator.and_then(|decorator| injectable_error(class, decorator));
            let argument_failed =
                !argument_errors.is_empty() || (primary.is_none() && injectable_error.is_some());
            let mut injectable_failed = injectable_error.is_some();
            let argument_errors = argument_errors.into_iter().chain(injectable_error);
            result.diagnostics.extend(argument_errors.map(OxcDiagnostic::from));
            if !argument_failed {
                // `inputs:`/`outputs:` forms ngtsc rejects, rather than dropping them silently.
                let io_errors = decorator_io_errors(
                    allocator,
                    class,
                    Some(source),
                    string_consts,
                    options.angular_version,
                );
                result.diagnostics.extend(io_errors.iter().cloned());
                if io_errors.is_empty() {
                    // Constructor parameter decorators: ngtsc's
                    // `getConstructorDependencies` (arity, unexpected decorators)
                    // runs only once the io/query checks passed.
                    let param_errors = param_decorator_errors(class, string_consts);
                    result.diagnostics.extend(param_errors.iter().cloned());
                    if param_errors.is_empty() {
                        // NG2003 comes once the parameters are read.
                        let token_error = param_token_error(class, import_map, string_consts);
                        let error = token_error
                            .or_else(|| {
                                directive_flag_error(class, string_consts, options.angular_version)
                            })
                            .or_else(|| host_directives_error(allocator, class, string_consts))
                            .or_else(|| selector_syntax_error(class, string_consts));
                        if error.is_some() {
                            result.diagnostics.extend(error);
                        } else {
                            // The component handler reads its own fields after
                            // `extractDirectiveMetadata` — including the constructor
                            // checks above — has passed.
                            let found =
                                component_errors(class, string_consts, options.angular_version);
                            stops = found.stops;
                            local_imports = found.imports;
                            is_analyzed = matches!(primary, Some(("NgModule", _)));
                            stops |= module_errors
                                .iter()
                                .any(|error| error.severity == oxc_diagnostics::Severity::Error);
                            // Last comes the metadata for TestBed. An error there
                            // is thrown, so those that aren't are lost.
                            let has_handler = primary.is_some()
                                || injectable_decorator.is_some()
                                || service_decorator.is_some();
                            let duplicate = if has_handler
                                && options.emit_class_metadata
                                && !options.advanced_optimizations
                                && !found.is_fatal
                            {
                                duplicate_decorated_members_error(allocator, class)
                            } else {
                                None
                            };
                            if let Some(error) = duplicate {
                                result.diagnostics.push(error);
                                stops = true;
                                is_analyzed = false;
                                injectable_failed = true;
                            } else {
                                let strict_error = primary
                                    .filter(|_| options.strict_standalone)
                                    .and_then(|(kind, decorator)| {
                                        strict_standalone_error(kind, decorator, string_consts)
                                    });
                                // It is the first error of the class, and was thrown at first.
                                if strict_error.is_some()
                                    && options
                                        .angular_version
                                        .is_some_and(|v| !v.keeps_strict_standalone_metadata())
                                {
                                    result.diagnostics.extend(strict_error);
                                    stops = true;
                                } else {
                                    primary_failed &= found.is_fatal;
                                    result
                                        .diagnostics
                                        .extend(strict_error.filter(|_| !found.is_fatal));
                                    result.diagnostics.extend(found.errors);
                                    result.diagnostics.append(&mut module_errors);
                                }
                            }
                        }
                    }
                }
            }
            // ngtsc analyzes the class, and then drops the analysis.
            let is_left_as_written =
                is_left_as_written(&non_exported, class, string_consts, options);
            let ctor_errors = ctor_errors(stops || is_left_as_written);
            stops |= is_left_as_written || !ctor_errors.is_empty();
            is_analyzed &= !is_left_as_written;
            result.diagnostics.extend(ctor_errors);
            if result.diagnostics.len() > errors_before {
                let errors = &mut result.diagnostics[errors_before..];
                string_consts.soften_left_out_errors(errors);
                // An error without a code is OXC's own: ngtsc reads the class.
                primary_failed &= errors.iter().any(|error| {
                    error.severity == oxc_diagnostics::Severity::Error
                        && error.code.number.is_some()
                });
                if primary_failed {
                    found_failed.primary.insert(class.span);
                }
                if injectable_decorator.is_some()
                    && (injectable_failed
                        || !param_decorator_errors(class, string_consts).is_empty()
                        || options.strict_injection_parameters
                            && injectable_param_token_error(
                                class,
                                import_map,
                                string_consts,
                                strict_scope(),
                            )
                            .is_some())
                {
                    found_failed.injectable.insert(class.span);
                }
            }
            if !stops || is_analyzed {
                // The checks ngtsc's `resolve` makes once every class is analyzed.
                // With an error there it doesn't look at the template either.
                let deferred = local_imports.named.as_ref().and_then(|named| {
                    #[cfg(feature = "cross_file_elision")]
                    let earlier_marks = |name: &str| -> usize {
                        let import_selector = import_selector
                            .as_ref()
                            .map_or(&local_selector as ImportSelector<'_>, |f| f);
                        let mut deferrable_marks = deferrable_marks.borrow_mut();
                        let mut marks = 0;
                        for other in &declared_classes {
                            let other = other.class;
                            if other.span.start >= class.span.start {
                                continue;
                            }
                            let (string_consts, import_map) =
                                nested_scopes.names(other, file_scope);
                            let marked = deferrable_marks.entry(other.span).or_insert_with(|| {
                                component_deferrable_marks(
                                    allocator,
                                    other,
                                    path,
                                    source,
                                    options,
                                    import_map,
                                    string_consts,
                                    resolved_resources,
                                    import_selector,
                                )
                            });
                            let marked = marked.known.iter().chain(&marked.possible);
                            marks += marked.filter(|m| m.as_str() == name).count();
                        }
                        marks
                    };
                    #[cfg(not(feature = "cross_file_elision"))]
                    let earlier_marks = |_: &str| 0;
                    let (_, decorator) = primary?;
                    let config = crate::directive::class_decorator_config(decorator)?;
                    let file = DeferredFile {
                        #[cfg(feature = "cross_file_elision")]
                        path,
                        program: &parser_ret.program,
                        scoping: semantic.scoping(),
                        classes: &declared_classes,
                        consts_of: &consts_of,
                        version: options.angular_version,
                        implicit_standalone,
                        #[cfg(feature = "cross_file_elision")]
                        analyzer: cross_file_analyzer
                            .as_ref()
                            .filter(|_| options.resolve_imported_values),
                    };
                    Some(deferred_scope(&file, class, config, named, &earlier_marks))
                });
                let mut deferred = deferred.unwrap_or_default();
                let mut errors = std::mem::take(&mut deferred.errors);
                let last = deferred.is_final.then_some(errors.len());
                errors.extend(standalone_import_errors(
                    &local_imports,
                    &declared_classes,
                    &consts_of,
                    implicit_standalone,
                ));
                let scopes = module_scopes.get_or_insert_with(|| {
                    ModuleScopes::new(&declared_classes, &consts_of, read_foreign)
                });
                let mut only_error = None;
                match primary {
                    Some(("NgModule", _)) => match scopes.module_errors(
                        class,
                        &declared_classes,
                        &consts_of,
                        implicit_standalone,
                    ) {
                        Ok(found) => errors.extend(found),
                        Err(error) => only_error = Some(error),
                    },
                    Some((kind, _)) => {
                        errors.extend(scopes.duplicate_declaration_error(class, kind));
                    }
                    None => {}
                }
                if let Some(error) = only_error {
                    errors = vec![error];
                } else if let Some((kind, decorator)) = primary
                    && let Some(config) = crate::directive::class_decorator_config(decorator)
                {
                    let fields: &[&str] = match kind {
                        "Component" => &["providers", "viewProviders"],
                        "Pipe" => &[],
                        _ => &["providers"],
                    };
                    for field in fields {
                        if let Some(expr) = crate::directive::config_property(config, field) {
                            errors.extend(provider_errors(expr, string_consts));
                        }
                    }
                    if matches!(kind, "Component" | "Directive")
                        && let Some(expr) =
                            crate::directive::config_property(config, "hostDirectives")
                    {
                        let consts = string_consts;
                        let file = FileInfo { allocator, source, consts, implicit_standalone };
                        let found = host_directive_errors(expr, file);
                        let (warnings, found): (Vec<_>, Vec<_>) =
                            found.into_iter().partition(|e| e.severity == Severity::Warning);
                        result.diagnostics.extend(warnings);
                        errors.extend(found);
                    }
                }
                errors.truncate(last.unwrap_or(errors.len()));
                if matches!(primary, Some(("Component", _))) {
                    // ngtsc has read the template by now, and what is wrong with that comes
                    // first, or along with these.
                    deferred.errors = errors;
                    resolved = deferred;
                } else {
                    stops |= !errors.is_empty();
                    result.diagnostics.extend(errors);
                }
            }
            if stops {
                // ngtsc compiles no class whose decorator it can't analyze,
                // nor reports the errors of its template. A build tool still
                // has to watch the files the component names.
                if let Some(metadata) = extract_component_metadata(
                    allocator,
                    class,
                    implicit_standalone,
                    import_map,
                    Some(source),
                    string_consts,
                ) {
                    let template_url = metadata.template_url.iter();
                    let urls = template_url.chain(&metadata.style_urls);
                    result.dependencies.extend(urls.map(ToString::to_string));
                }
                continue;
            }

            if let Some(mut metadata) = extract_component_metadata(
                &allocator,
                class,
                implicit_standalone,
                import_map,
                Some(source),
                string_consts,
            ) {
                // The declaration as ngtsc reports it: with its decorators and
                // modifiers.
                metadata.class_span.start = class
                    .decorators
                    .first()
                    .map_or(stmt_start, |decorator| decorator.span.start.min(stmt_start));
                metadata.is_signal &= options.reads_signals_flag();
                metadata.control_create =
                    metadata.control_create.filter(|_| options.supports_control_feature());
                // Track external resource dependencies before resolution so build tools
                // still learn which sibling files to watch when the resource isn't in
                // `resolved_resources` or compilation fails downstream.
                if let Some(template_url) = &metadata.template_url {
                    result.dependencies.push(template_url.to_string());
                }
                if !options.external_runtime_styles {
                    for style_url in &metadata.style_urls {
                        result.dependencies.push(style_url.to_string());
                    }
                }

                result.unprocessed_styles.extend(use_processed_styles(
                    allocator,
                    &mut metadata.styles,
                    None,
                    options,
                ));

                // 3. Resolve external styles and merge into metadata
                let missing_style_urls =
                    resolve_styles(allocator, &mut metadata, resolved_resources, path, options);

                // 4. Resolve template from inline or external source
                let (template_source, missing_template_url) =
                    resolve_template(&metadata, resolved_resources);
                let class_name = metadata.class_name.to_string();

                // Resources were provided but a templateUrl or styleUrl was
                // not among them (#314).
                if let Some(update) = &mut update {
                    let result = &mut *update.result;
                    result.template_url = metadata.template_url.as_ref().map(ToString::to_string);
                    result.style_urls =
                        metadata.style_urls.iter().map(ToString::to_string).collect();
                    result.missing_template_url = missing_template_url;
                    result.missing_style_urls = missing_style_urls;
                    // An empty file is what an editor's truncate-then-write leaves of a template
                    // for a moment; there is nothing to send until the next save.
                    if metadata.template_url.is_some()
                        && template_source.as_deref().is_some_and(str::is_empty)
                    {
                        continue;
                    }
                } else if missing_template_url.is_some() || !missing_style_urls.is_empty() {
                    let template = missing_template_url.as_deref().map(MissingResource::Template);
                    let styles =
                        missing_style_urls.iter().map(|url| MissingResource::Stylesheet(url));
                    result.diagnostics.extend(resource_not_found_errors(
                        allocator,
                        class,
                        string_consts,
                        template.into_iter().chain(styles),
                    ));
                }

                if let Some(template_string) = template_source {
                    // Allocate template in arena so it has the allocator's lifetime.
                    // This is needed because namespace_registry outlives the template_source.
                    let template = allocator.alloc_str(&template_string);
                    // 4.5 Extract view queries from the class (for @ViewChild/@ViewChildren)
                    // These need to be passed to compile_component_full so predicates can be pooled
                    // 4.5/4.6 View and content queries: member decorators and signal
                    // queries, then `queries:` in the decorator, as ngtsc orders them.
                    // Predicates are pooled by compile_component_full.
                    let (view_queries, content_queries) =
                        extract_class_queries(allocator, class, Some(source), string_consts);

                    // Collect content query property names for .d.ts generation
                    // (before content_queries is moved into compile_component_full)
                    let content_query_names: Vec<String> =
                        content_queries.iter().map(|q| q.property_name.to_string()).collect();

                    // ngc's `DeferredSymbolTracker.canDefer` (#313): `@defer`
                    // may replace an import declaration with dynamic `import()`s
                    // when no specifier in it is referenced in the compiled
                    // output or anywhere in this file except the `imports`
                    // entries the file's components mark as deferrable
                    // candidates. An explicit `deferredImports` entry is such a
                    // reference: OXC keeps its static import.
                    //
                    // The type of a constructor parameter is none. Since 22.3.2
                    // the output writes it with the file's import, which then
                    // stays next to the `import()`. A default import was already
                    // written so before, but ngtsc removed it all the same, and
                    // the factory failed: it isn't deferred here.
                    #[cfg(feature = "cross_file_elision")]
                    let keeps_ctor_types = options
                        .angular_version
                        .is_none_or(|version| version.reuses_constructor_type_imports());
                    #[cfg(feature = "cross_file_elision")]
                    let can_defer = |name: &str, marked: &[Ident<'_>]| -> bool {
                        let import_elision = &import_elision_mut;
                        import_elision.declaration_specifiers(name).iter().all(|specifier| {
                            let Some(references) = import_elision.value_reference_count(specifier)
                            else {
                                return false;
                            };
                            if import_elision.is_kept_by_output(specifier)
                                || import_elision.is_key_outside_types(specifier)
                                || (!keeps_ctor_types && import_elision.is_ctor_type(specifier))
                            {
                                return false;
                            }
                            let marks_of = |marked: &[Ident<'_>]| {
                                marked.iter().filter(|m| m.as_str() == specifier.as_str()).count()
                            };
                            let mut marks = marks_of(marked);
                            if marks < references
                                && references != usize::MAX
                                && let Some(import_selector) = &import_selector
                            {
                                let mut deferrable_marks = deferrable_marks.borrow_mut();
                                // Every class the transform compiles, nested
                                // ones too.
                                for other in &declared_classes {
                                    let other = other.class;
                                    let (string_consts, import_map) =
                                        nested_scopes.names(other, file_scope);
                                    if other.span == class.span {
                                        continue;
                                    }
                                    let marked =
                                        deferrable_marks.entry(other.span).or_insert_with(|| {
                                            component_deferrable_marks(
                                                allocator,
                                                other,
                                                path,
                                                source,
                                                options,
                                                import_map,
                                                string_consts,
                                                resolved_resources,
                                                import_selector,
                                            )
                                        });
                                    marks += marks_of(&marked.known);
                                }
                            }
                            marks > 0 && marks >= references
                        })
                    };
                    #[cfg(feature = "cross_file_elision")]
                    let (import_selector, can_defer) = (
                        import_selector
                            .as_ref()
                            .map_or(&local_selector as ImportSelector<'_>, |f| f),
                        &can_defer as CanDefer<'_>,
                    );
                    #[cfg(not(feature = "cross_file_elision"))]
                    let can_defer = |_: &str, _: &[Ident<'_>]| false;
                    #[cfg(not(feature = "cross_file_elision"))]
                    let (import_selector, can_defer) =
                        (&local_selector as ImportSelector<'_>, &can_defer as CanDefer<'_>);
                    let (import_selector, can_defer) = (Some(import_selector), Some(can_defer));
                    #[cfg(feature = "cross_file_elision")]
                    let component_scopes =
                        component_scopes.as_ref().map(|f| f as &dyn ComponentScopes);
                    #[cfg(not(feature = "cross_file_elision"))]
                    let component_scopes: Option<&dyn ComponentScopes> = None;

                    // A component that `ɵɵreplaceMetadata` of the version can't update has no
                    // HMR code, nor has a partial declaration, which has no definition yet, or
                    // a member of a `namespace` or `case` clause, which has nowhere to put it.
                    let hmr_form =
                        HmrForm::of_component(options.angular_version, metadata.encapsulation);
                    let options = if options.hmr
                        && (hmr_form.is_none()
                            || options.compilation_mode == crate::CompilationMode::Partial
                            || !site.takes_statements()
                            || nested_scopes.has_local_values(class)
                            || ambiguous_names.contains(class_name.as_str()))
                    {
                        result.has_component_without_hmr = true;
                        no_hmr_options
                            .get_or_init(|| TransformOptions { hmr: false, ..options.clone() })
                    } else {
                        options
                    };

                    let file = FileInfo {
                        allocator,
                        source,
                        consts: string_consts,
                        implicit_standalone: options.implicit_standalone(),
                    };

                    #[cfg(feature = "cross_file_elision")]
                    if let Some(analyzer) = &cross_file_analyzer {
                        name_foreign_deferred(
                            allocator,
                            &mut metadata,
                            &mut resolved,
                            (analyzer, path, source),
                            &mut file_namespace_registry,
                        );
                    }

                    // 4. Compile the template and generate ɵcmp/ɵfac
                    // Pass the shared pool index to ensure unique constant names
                    // Pass the file-level namespace registry to ensure consistent namespace assignments
                    match compile_component_full(
                        &allocator,
                        template,
                        &mut metadata,
                        path,
                        &lines,
                        options,
                        view_queries,
                        content_queries,
                        &mut class_lines,
                        shared_pool_index,
                        &mut shared_pool,
                        &mut file_namespace_registry,
                        import_map,
                        resolved_resources,
                        import_selector,
                        can_defer,
                        component_scopes,
                        Some(file),
                        update.as_ref().map(|update| update.same_source),
                        &mut map_files,
                        resolved,
                    ) {
                        Ok(mut compilation_result) => {
                            // Update the shared pool index for the next component
                            shared_pool_index = compilation_result.next_pool_index;
                            apply_inherited_fixups(
                                allocator,
                                &emitter.0,
                                std::mem::take(&mut compilation_result.inherited_fixups),
                                &mut inline_style_cmps,
                                &mut class_definitions,
                                &mut compilation_result.declarations_js,
                            );

                            result.diagnostics.append(&mut compilation_result.warnings);
                            #[cfg(feature = "cross_file_elision")]
                            if compilation_result.resolves_at_runtime {
                                runtime_components.push(class_name.to_string());
                            }

                            // `@defer` loads these with a dynamic `import()` now.
                            for name in &compilation_result.implicitly_deferred_imports {
                                import_elision_mut.elide(Ident::from_in(name.as_str(), allocator));
                            }
                            for name in &compilation_result.explicitly_deferred_imports {
                                *explicitly_deferred_imports.entry(name.clone()).or_default() += 1;
                            }

                            // Stylesheet `<link>`s in the template are watched
                            // files like decorator `styleUrls`, and a missing
                            // one is the same non-fatal diagnostic.
                            for style_url in &compilation_result.template_style_urls {
                                result.dependencies.push(style_url.clone());
                            }
                            if update.is_none() && !compilation_result.missing_link_urls.is_empty()
                            {
                                result.diagnostics.extend(resource_not_found_errors(
                                    allocator,
                                    class,
                                    string_consts,
                                    compilation_result
                                        .missing_link_urls
                                        .iter()
                                        .map(|url| MissingResource::LinkedStylesheet(url)),
                                ));
                            }
                            result
                                .missing_link_urls
                                .extend(compilation_result.missing_link_urls.iter().cloned());
                            result
                                .unprocessed_styles
                                .extend_from_slice(&compilation_result.unprocessed_styles);

                            let component_id = hmr_component_id(path, &class_name, options);

                            let component_decorator =
                                find_component_decorator(&class.decorators, string_consts);

                            // Store for HMR if enabled
                            if options.hmr {
                                result.template_updates.insert(
                                    component_id.clone(),
                                    compilation_result.template_js.clone().unwrap_or_default(),
                                );
                                if let Some(decorator) = component_decorator {
                                    let callee = match &decorator.expression {
                                        Expression::CallExpression(call) => call.callee.span(),
                                        expression => expression.span(),
                                    };
                                    result.component_decorators.insert(
                                        component_id.clone(),
                                        source[callee.start as usize..callee.end as usize]
                                            .to_string(),
                                    );
                                }
                                let style_urls = metadata.style_urls.iter();
                                hmr_components.push(HmrComponent {
                                    class_name,
                                    fingerprint: String::new(),
                                    template_url: metadata
                                        .template_url
                                        .as_ref()
                                        .map(ToString::to_string),
                                    style_urls: style_urls
                                        .map(ToString::to_string)
                                        .chain(
                                            compilation_result.template_style_urls.iter().cloned(),
                                        )
                                        .collect(),
                                });
                            }

                            // Track the decorator span to remove
                            if let Some(decorator) = component_decorator {
                                decorator_spans_to_remove.push(decorator.span);
                            }
                            // Collect member and constructor parameter decorators
                            collect_angular_decorator_spans(
                                class,
                                string_consts,
                                &mut decorator_spans_to_remove,
                            );

                            // Store the ɵfac/ɵcmp definitions.
                            // Order: ɵfac BEFORE ɵcmp (Angular convention).
                            // External declarations (child view functions, constants) go BEFORE the class.
                            // Note: The /*@__PURE__*/ annotation is already included in cmp_js by the emitter.
                            // ES2022 style: static fields INSIDE the class body
                            let mut property_assignments = EmittedCode::default();
                            property_assignments
                                .push_static_field("ɵfac", &compilation_result.fac_js);
                            property_assignments
                                .push_static_field("ɵcmp", &compilation_result.cmp_js);

                            // Check if the class also has an @Injectable decorator.
                            // @Injectable is SHARED precedence and can coexist with @Component.
                            let has_injectable = compiled_injectable_metadata(
                                &non_exported,
                                allocator,
                                class,
                                source,
                                string_consts,
                            );
                            if let Some(injectable_metadata) = &has_injectable {
                                if let Some(span) = find_injectable_decorator(
                                    &class.decorators,
                                    Some(string_consts),
                                )
                                .map(|d| d.span)
                                {
                                    decorator_spans_to_remove.push(span);
                                }
                                if let Some(inj_def) = generate_injectable_definition_from_decorator(
                                    &allocator,
                                    file_namespace_registry.angular_core_ns().as_str(),
                                    injectable_metadata,
                                    options.compilation_mode,
                                    options.angular_version,
                                ) {
                                    property_assignments.push_static_field(
                                        "ɵprov",
                                        &emitter.expression(&inj_def.prov_definition),
                                    );
                                }
                            }
                            let has_injectable = has_injectable.is_some();

                            // Split declarations into two groups:
                            // 1. decls_before_class: child view functions, constants (needed BEFORE class)
                            // 2. decls_after_class: metadata, debug info, HMR code (references class, needs AFTER)
                            //
                            // The order follows ngtsc's `compileResults`
                            // (annotations/common/src/util.ts): class metadata, then
                            // class debug info, then the HMR initializer.
                            let decls_before_class = compilation_result.declarations_js.clone();
                            let mut decls_after_class = EmittedCode::default();

                            // Add class metadata for TestBed support (before debug info and HMR)
                            let class_metadata = component_class_metadata(
                                allocator,
                                class,
                                source,
                                template,
                                &metadata,
                                compilation_result.has_defer_block,
                                options,
                                string_consts,
                                import_map,
                                &mut file_namespace_registry,
                            );
                            let class_metadata_js =
                                class_metadata.as_ref().map(|expr| emitter.expression(expr));

                            if let Some(update) = &mut update {
                                update.finish(
                                    &metadata,
                                    compilation_result,
                                    class_metadata
                                        .as_ref()
                                        .zip(class_metadata_js.as_ref().map(|js| js.code.as_str())),
                                    &file_namespace_registry,
                                    &top_level_names(&parser_ret.program),
                                    hmr_form.unwrap_or_default(),
                                );
                                continue;
                            }

                            if let Some(metadata_js) = &class_metadata_js {
                                decls_after_class.push_line(metadata_js);
                                decls_after_class.push_str(";");
                            }

                            // Add class debug info (after class metadata, before HMR)
                            if let Some(debug_info_js) = &compilation_result.class_debug_info_js {
                                decls_after_class.push_line(debug_info_js);
                                decls_after_class.push_str(";");
                            }

                            // Add HMR initializer last
                            if let Some(reads) = compilation_result.hmr_reads.take() {
                                let top_level_names = file_top_level_names
                                    .get_or_insert_with(|| top_level_names(&parser_ret.program));
                                let parameters = hmr_parameters(
                                    &metadata,
                                    reads,
                                    class_metadata.as_ref(),
                                    &file_namespace_registry,
                                    top_level_names,
                                );
                                let initializer = hmr_initializer(
                                    allocator,
                                    &metadata,
                                    &component_id,
                                    parameters,
                                    hmr_form.unwrap_or_default(),
                                );
                                decls_after_class.push_line(&emitter.expression(&initializer));
                                decls_after_class.push_str(";");
                            }

                            class_definitions.insert(
                                class.span,
                                (property_assignments, decls_before_class, decls_after_class),
                            );
                            if let Some(cmp_definition) = compilation_result.cmp_definition.take() {
                                inline_style_cmps.push(InlineStyleCmp {
                                    class_span: class.span,
                                    cmp_definition,
                                    cmp_js: compilation_result.cmp_js.clone(),
                                    template_positions: compilation_result.template_positions,
                                });
                            }
                            class_positions.push((class.span, class.body.span.end));

                            // Generate .d.ts type declaration for this component
                            let type_argument_count = class
                                .type_parameters
                                .as_ref()
                                .map_or(0, |tp| tp.params.len() as u32);
                            if in_dts {
                                let host_directive_types: Vec<String> = metadata
                                    .host_directives
                                    .iter()
                                    .map(|hd| match (&hd.source_module, hd.namespace) {
                                        // `ns.X`, or an import: the module's export.
                                        (Some(module), _) => dts_host_directive_ref(
                                            module,
                                            hd.export_name.unwrap_or(hd.directive).as_str(),
                                            &hd.members,
                                            &mut dts_namespace_registry,
                                        ),
                                        // `ns.X` with no module to alias: as written.
                                        (None, Some(namespace)) => {
                                            dts::export_member(&namespace, &hd.directive)
                                        }
                                        (None, None) => hd.directive.to_string(),
                                    })
                                    .collect();
                                let accept_types = crate::directive::input_transform_types(
                                    class,
                                    string_consts,
                                    source,
                                    &parser_ret.program.comments,
                                    dts_core_namespace.as_str(),
                                    &dts_transform_param,
                                    &mut |module, export| {
                                        dts_module_ref(
                                            allocator,
                                            module,
                                            export,
                                            &mut dts_namespace_registry,
                                        )
                                    },
                                );
                                result.dts_declarations.push(dts_entry(
                                    dts::generate_component_dts(
                                        dts_core_namespace.as_str(),
                                        &metadata,
                                        type_argument_count,
                                        &content_query_names,
                                        has_injectable.then_some(prov_type),
                                        &compilation_result.ng_content_selectors,
                                        &accept_types,
                                        &host_directive_types,
                                    ),
                                ));
                            }

                            result.component_count += 1;
                        }
                        Err(diags) => {
                            result.diagnostics.extend(diags);
                        }
                    }
                } else if resolved_resources.is_none()
                    && let Some(template_url) = &metadata.template_url
                {
                    // No resources were passed at all: the class is emitted
                    // without its compiled definition, so fail loudly instead
                    // of letting the build ship a broken component (#314).
                    result.diagnostics.extend(
                        resource_not_found_errors(
                            allocator,
                            class,
                            string_consts,
                            [MissingResource::Template(template_url)],
                        )
                        .into_iter()
                        .map(|error| {
                            error.with_help(
                                "The component was emitted without its compiled definition.",
                            )
                        }),
                    );
                }
                // A `template:` value that isn't statically resolvable reaches
                // neither branch: `component_errors` reported it.
            } else {
                // Not a @Component - check if it's a @Directive
                // We need to compile @Directive classes properly to generate ɵdir/ɵfac
                // definitions. This prevents Angular's JIT runtime from processing
                // the directive and creating conflicting property definitions (like
                // ɵfac getters) that interfere with the AOT-compiled assignments.
                if let Some(mut directive_metadata) = extract_directive_metadata(
                    &allocator,
                    class,
                    implicit_standalone,
                    Some(source),
                    string_consts,
                ) {
                    directive_metadata.is_signal &= options.reads_signals_flag();
                    directive_metadata.control_create = directive_metadata
                        .control_create
                        .filter(|_| options.supports_control_feature());
                    // Track decorator span for removal
                    if let Some(span) =
                        find_directive_decorator(&class.decorators, Some(string_consts))
                            .map(|d| d.span)
                    {
                        decorator_spans_to_remove.push(span);
                    }
                    // Collect member and constructor parameter decorators
                    collect_angular_decorator_spans(
                        class,
                        string_consts,
                        &mut decorator_spans_to_remove,
                    );

                    // Resolve namespace imports for directive constructor deps.
                    // Directives can inject services from other modules (e.g., Store from @ngrx/store),
                    // so factory deps must use namespace-prefixed references (e.g., i1.Store).
                    if let Some(ref mut deps) = directive_metadata.deps {
                        resolve_factory_dep_namespaces(
                            &allocator,
                            deps,
                            class,
                            string_consts,
                            import_map,
                            &mut file_namespace_registry,
                        );
                    }

                    // The `.d.ts` type of each host directive, read while each
                    // is still the name written in the file: the JS rewrite
                    // below uses the JS registry's aliases.
                    let host_directive_types: Vec<String> = if in_dts {
                        directive_metadata
                            .host_directives
                            .iter()
                            .map(|hd| match host_directive_source(&hd.directive, import_map) {
                                Some((module, export, members)) => dts_host_directive_ref(
                                    &module,
                                    export.as_str(),
                                    &members,
                                    &mut dts_namespace_registry,
                                ),
                                None => dts::extract_directive_name_from_expr(&hd.directive),
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };

                    // Resolve namespace imports for hostDirectives references.
                    // Host directive references (e.g., BrnTooltipTrigger from '@spartan-ng/brain/tooltip')
                    // must use namespace-prefixed references (e.g., i1.BrnTooltipTrigger) because the
                    // original named import may be elided and replaced by a namespace import.
                    resolve_host_directive_namespaces(
                        &allocator,
                        &mut directive_metadata.host_directives,
                        import_map,
                        &mut file_namespace_registry,
                    );

                    // Compile directive and generate definitions
                    // Pass shared_pool_index to ensure unique constant names across the file
                    let definitions = generate_directive_definitions(
                        &allocator,
                        file_namespace_registry.angular_core_ns().as_str(),
                        &directive_metadata,
                        shared_pool_index,
                        &mut shared_pool,
                        options.compilation_mode,
                        options.angular_version,
                        options.legacy_optional_chaining,
                    );

                    // Update shared_pool_index for the next compilation
                    shared_pool_index = definitions.next_pool_index;
                    result.diagnostics.extend(definitions.errors);

                    let class_name = directive_metadata.name.to_string();
                    // Order: ɵfac BEFORE ɵdir (Angular convention)
                    // ES2022 style: static fields INSIDE the class body
                    let mut property_assignments = static_fields([
                        ("ɵfac", emitter.expression(&definitions.fac_definition)),
                        ("ɵdir", emitter.expression(&definitions.dir_definition)),
                    ]);

                    // Check if the class also has an @Injectable decorator.
                    // @Injectable is SHARED precedence and can coexist with @Directive.
                    let has_injectable = compiled_injectable_metadata(
                        &non_exported,
                        allocator,
                        class,
                        source,
                        string_consts,
                    );
                    if let Some(injectable_metadata) = &has_injectable {
                        if let Some(span) =
                            find_injectable_decorator(&class.decorators, Some(string_consts))
                                .map(|d| d.span)
                        {
                            decorator_spans_to_remove.push(span);
                        }
                        if let Some(inj_def) = generate_injectable_definition_from_decorator(
                            &allocator,
                            file_namespace_registry.angular_core_ns().as_str(),
                            injectable_metadata,
                            options.compilation_mode,
                            options.angular_version,
                        ) {
                            property_assignments.push_static_field(
                                "ɵprov",
                                &emitter.expression(&inj_def.prov_definition),
                            );
                        }
                    }
                    let has_injectable = has_injectable.is_some();

                    // Generate .d.ts type declaration for this directive
                    let type_argument_count =
                        class.type_parameters.as_ref().map_or(0, |tp| tp.params.len() as u32);
                    directive_metadata.type_argument_count = type_argument_count;
                    if in_dts {
                        let accept_types = crate::directive::input_transform_types(
                            class,
                            string_consts,
                            source,
                            &parser_ret.program.comments,
                            dts_core_namespace.as_str(),
                            &dts_transform_param,
                            &mut |module, export| {
                                dts_module_ref(
                                    allocator,
                                    module,
                                    export,
                                    &mut dts_namespace_registry,
                                )
                            },
                        );
                        result.dts_declarations.push(dts_entry(dts::generate_directive_dts(
                            dts_core_namespace.as_str(),
                            &directive_metadata,
                            has_injectable.then_some(prov_type),
                            &accept_types,
                            &host_directive_types,
                        )));
                    }

                    // Emit setClassMetadata for TestBed support (overrideDirective +
                    // signal members), mirroring the @Component path.
                    let decls_after_class = build_set_class_metadata_decls(
                        &allocator,
                        class,
                        &class_name,
                        options,
                        source,
                        string_consts,
                        import_map,
                        &mut file_namespace_registry,
                        &emitter,
                    );

                    class_positions.push((class.span, class.body.span.end));
                    // Constants pooled by the host bindings are declared before the class.
                    let mut decls_before_class = EmittedCode::default();
                    for stmt in &definitions.statements {
                        decls_before_class.push_line(&emitter.statement(stmt));
                    }

                    class_definitions.insert(
                        class.span,
                        (property_assignments, decls_before_class, decls_after_class),
                    );
                } else if let Some(mut pipe_metadata) = extract_pipe_metadata_in(
                    allocator,
                    class,
                    implicit_standalone,
                    Some(source),
                    Some(string_consts),
                ) {
                    // Not a @Component or @Directive - check if it's a @Pipe (PRIMARY)
                    // We need to compile @Pipe classes to generate ɵpipe and ɵfac definitions.
                    // - ɵpipe: Pipe definition for Angular's pipe system
                    // - ɵfac: Factory function for dependency injection (when pipe has constructor deps)

                    // Track decorator span for removal
                    if let Some(span) =
                        find_pipe_decorator(&class.decorators, Some(string_consts)).map(|d| d.span)
                    {
                        decorator_spans_to_remove.push(span);
                    }
                    // Collect member and constructor parameter decorators
                    collect_angular_decorator_spans(
                        class,
                        string_consts,
                        &mut decorator_spans_to_remove,
                    );

                    // Resolve namespace imports for pipe constructor deps
                    if let Some(ref mut deps) = pipe_metadata.deps {
                        resolve_factory_dep_namespaces(
                            &allocator,
                            deps,
                            class,
                            string_consts,
                            import_map,
                            &mut file_namespace_registry,
                        );
                    }

                    // Compile pipe and generate both ɵfac and ɵpipe definitions as external property assignments
                    if let Some(definition) = generate_full_pipe_definition_from_decorator(
                        &allocator,
                        file_namespace_registry.angular_core_ns().as_str(),
                        &pipe_metadata,
                        options.compilation_mode,
                        options.angular_version,
                    ) {
                        let class_name = pipe_metadata.class_name.to_string();
                        // Order: ɵfac BEFORE ɵpipe (Angular convention)
                        // ES2022 style: static fields INSIDE the class body
                        let mut property_assignments = static_fields([
                            ("ɵfac", emitter.expression(&definition.fac_definition)),
                            ("ɵpipe", emitter.expression(&definition.pipe_definition)),
                        ]);

                        // Check if the class also has an @Injectable decorator (issue #65).
                        // @Injectable is SHARED precedence and can coexist with @Pipe.
                        let has_injectable = compiled_injectable_metadata(
                            &non_exported,
                            allocator,
                            class,
                            source,
                            string_consts,
                        );
                        if let Some(injectable_metadata) = &has_injectable {
                            if let Some(span) =
                                find_injectable_decorator(&class.decorators, Some(string_consts))
                                    .map(|d| d.span)
                            {
                                decorator_spans_to_remove.push(span);
                            }
                            if let Some(inj_def) = generate_injectable_definition_from_decorator(
                                &allocator,
                                file_namespace_registry.angular_core_ns().as_str(),
                                injectable_metadata,
                                options.compilation_mode,
                                options.angular_version,
                            ) {
                                property_assignments.push_static_field(
                                    "ɵprov",
                                    &emitter.expression(&inj_def.prov_definition),
                                );
                            }
                        }
                        let has_injectable = has_injectable.is_some();

                        // Generate .d.ts type declaration for this pipe
                        let type_argument_count =
                            class.type_parameters.as_ref().map_or(0, |tp| tp.params.len() as u32);
                        if in_dts {
                            result.dts_declarations.push(dts_entry(dts::generate_pipe_dts(
                                dts_core_namespace.as_str(),
                                &pipe_metadata,
                                type_argument_count,
                                has_injectable.then_some(prov_type),
                            )));
                        }

                        // Emit setClassMetadata for TestBed support (overridePipe).
                        let decls_after_class = build_set_class_metadata_decls(
                            &allocator,
                            class,
                            &class_name,
                            options,
                            source,
                            string_consts,
                            import_map,
                            &mut file_namespace_registry,
                            &emitter,
                        );

                        class_positions.push((class.span, class.body.span.end));
                        class_definitions.insert(
                            class.span,
                            (property_assignments, EmittedCode::default(), decls_after_class),
                        );
                    }
                } else if let Some(mut ng_module_metadata) = extract_ng_module_metadata_in(
                    allocator,
                    class,
                    Some(source),
                    Some(string_consts),
                ) {
                    // Not a @Component, @Directive, @Injectable, or @Pipe - check if it's an @NgModule
                    // We need to compile @NgModule classes to generate ɵmod, ɵfac, and ɵinj definitions.
                    // - ɵmod: NgModule definition
                    // - ɵfac: Factory function for instantiation (with constructor dependencies)
                    // - ɵinj: Injector definition with providers and imports

                    // Track decorator span for removal
                    if let Some(span) =
                        find_ng_module_decorator(&class.decorators, Some(string_consts))
                            .map(|d| d.span)
                    {
                        decorator_spans_to_remove.push(span);
                    }
                    // Collect member and constructor parameter decorators
                    collect_angular_decorator_spans(
                        class,
                        string_consts,
                        &mut decorator_spans_to_remove,
                    );

                    // Resolve namespace imports for NgModule constructor deps
                    if let Some(ref mut deps) = ng_module_metadata.deps {
                        resolve_factory_dep_namespaces(
                            &allocator,
                            deps,
                            class,
                            string_consts,
                            import_map,
                            &mut file_namespace_registry,
                        );
                    }

                    // Read the lists like ngtsc: the partial declaration
                    // and the full-mode scope list what they give, and in
                    // both modes they are wrapped when one names a class
                    // declared later. An entry of a nested class that names a
                    // binding of its function or namespace stays as written.
                    let module_lists = resolve_ng_module_lists(
                        allocator,
                        &parser_ret.program,
                        class,
                        &mut ng_module_metadata,
                        string_consts,
                        site.nested.then(|| NestedNames { scoping: semantic.scoping(), source }),
                        import_map,
                        &import_elision_mut,
                        #[cfg(feature = "cross_file_elision")]
                        cross_file_analyzer
                            .as_ref()
                            .filter(|_| options.resolve_imported_values)
                            .map(|analyzer| (analyzer, path, source)),
                        &mut file_namespace_registry,
                        matches!(options.compilation_mode, crate::CompilationMode::Partial),
                    );

                    // Like ngtsc in full and partial compilation, ɵinj leaves
                    // out the directives, pipes and provider-less standalone
                    // components of `imports`, and lists what it keeps of a
                    // partly left out entry one by one (#623).
                    #[cfg_attr(not(feature = "cross_file_elision"), allow(unused_mut))]
                    if let Some(mut entries) =
                        crate::ng_module::injector_entries(class, string_consts)
                    {
                        #[cfg_attr(not(feature = "cross_file_elision"), allow(unused_mut))]
                        let mut plans = entries.local_plans(
                            class,
                            &parser_ret.program,
                            string_consts,
                            site.nested,
                        );
                        #[cfg(feature = "cross_file_elision")]
                        if options.resolve_imported_values
                            && let Some(analyzer) = &cross_file_analyzer
                        {
                            let mut class_name = ng_module_metadata.class_name.as_str();
                            if site.nested {
                                entries.retain_imported(string_consts);
                                // It names a class of the top level.
                                class_name = "";
                            }
                            plans.merge(&analyzer.injector_plans(
                                std::path::Path::new(path),
                                source,
                                class_name,
                                string_consts,
                                entries.imports(),
                                entries.exports(),
                            ));
                        }
                        entries.apply(
                            allocator,
                            &mut ng_module_metadata,
                            &plans,
                            &mut |specifier| {
                                file_namespace_registry
                                    .get_or_assign(&Ident::from(allocator.alloc_str(specifier)))
                            },
                        );
                    }

                    ng_module_metadata.reads_scope_later =
                        options.lazy_class_references || options.resolves_scopes();

                    // Compile NgModule and generate all definitions as external property assignments
                    if let Some(definition) = generate_full_ng_module_definition(
                        &allocator,
                        file_namespace_registry.angular_core_ns().as_str(),
                        &ng_module_metadata,
                        options.compilation_mode,
                        options.angular_version,
                    ) {
                        let class_name = ng_module_metadata.class_name.to_string();

                        // Generate static field definitions
                        // Order: ɵfac BEFORE ɵmod BEFORE ɵinj (Angular convention),
                        // and the ɵprov of an `@Injectable` last. ngtsc writes that
                        // one first (its injectable handler runs before the NgModule
                        // one), so its `factory: X.ɵfac` is undefined and `inject(X)`
                        // throws "record.factory is not a function".
                        // ES2022 style: static fields INSIDE the class body
                        let mut property_assignments = static_fields([
                            ("ɵfac", emitter.expression(&definition.fac_definition)),
                            ("ɵmod", emitter.expression(&definition.mod_definition)),
                            ("ɵinj", emitter.expression(&definition.inj_definition)),
                        ]);

                        // Check if the class also has an @Injectable decorator.
                        // @Injectable is SHARED precedence and can coexist with @NgModule.
                        let has_injectable = compiled_injectable_metadata(
                            &non_exported,
                            allocator,
                            class,
                            source,
                            string_consts,
                        );
                        if let Some(injectable_metadata) = &has_injectable {
                            if let Some(span) =
                                find_injectable_decorator(&class.decorators, Some(string_consts))
                                    .map(|d| d.span)
                            {
                                decorator_spans_to_remove.push(span);
                            }
                            if let Some(inj_def) = generate_injectable_definition_from_decorator(
                                &allocator,
                                file_namespace_registry.angular_core_ns().as_str(),
                                injectable_metadata,
                                options.compilation_mode,
                                options.angular_version,
                            ) {
                                property_assignments.push_static_field(
                                    "ɵprov",
                                    &emitter.expression(&inj_def.prov_definition),
                                );
                            }
                        }
                        let has_injectable = has_injectable.is_some();

                        // Generate .d.ts type declaration for this NgModule
                        let type_argument_count =
                            class.type_parameters.as_ref().map_or(0, |tp| tp.params.len() as u32);
                        if in_dts {
                            // Like ngtsc, the `.d.ts` lists the classes the
                            // lists give (ng_module/src/handler.ts:522-552),
                            // each as a type reference (`toR3Reference`).
                            let mut type_ref = |specifier: Option<&str>, name: &str| {
                                let registry = &mut dts_namespace_registry;
                                match specifier {
                                    Some(specifier) => {
                                        dts_module_ref(allocator, specifier, name, registry)
                                    }
                                    None => dts_type_ref(name, import_map, registry),
                                }
                            };
                            let [declarations, imports, exports] = match &module_lists {
                                Some(lists) => {
                                    // A build of an application writes no declaration files.
                                    if options.compilation_mode == crate::CompilationMode::Partial {
                                        result.diagnostics.extend(unread_entry_warnings(
                                            lists,
                                            &class_name,
                                            source,
                                            string_consts.reads_imports(),
                                            import_map,
                                        ));
                                    }
                                    use crate::ng_module::module_with_providers::ListKey;
                                    [ListKey::Declarations, ListKey::Imports, ListKey::Exports]
                                        .map(|key| lists.type_refs(key, &mut type_ref))
                                }
                                None => [
                                    &ng_module_metadata.declarations,
                                    &ng_module_metadata.imports,
                                    &ng_module_metadata.exports,
                                ]
                                .map(|list| {
                                    list.iter().map(|name| type_ref(None, name.as_str())).collect()
                                }),
                            };
                            result.dts_declarations.push(dts_entry(dts::generate_ng_module_dts(
                                dts_core_namespace.as_str(),
                                &ng_module_metadata,
                                type_argument_count,
                                has_injectable.then_some(prov_type),
                                [&declarations, &imports, &exports],
                            )));
                        }

                        // Emit setClassMetadata for TestBed support (overrideModule).
                        // ngtsc's `insertMetadataStatement` (ng_module/src/handler.ts)
                        // unshifts it in front of the ɵmod statements, so it comes
                        // before the `ɵɵsetNgModuleScope` IIFE.
                        let mut external_decls = build_set_class_metadata_decls(
                            &allocator,
                            class,
                            &class_name,
                            options,
                            source,
                            string_consts,
                            import_map,
                            &mut file_namespace_registry,
                            &emitter,
                        );
                        let mut statements = &definition.statements[..];
                        let has_statements = !without_statements.remove(&class.span);
                        #[cfg(feature = "cross_file_elision")]
                        if has_statements
                            && options.resolves_scopes()
                            && let Some(jit_scope) = &definition.jit_scope
                            && let Some((scope, others)) = statements.split_first()
                        {
                            statements = others;
                            static_modules.push(StaticModule {
                                class: class.span,
                                name: class_name.clone(),
                                scope: emitter.statement(scope),
                                jit_scope: emitter.statement(jit_scope),
                            });
                        }
                        if !has_statements {
                            // In a `namespace` or `case` clause, ngtsc leaves
                            // the scope out too: its components list their
                            // dependencies. Here the scope is what a component
                            // finds them by, so it is the one statement kept.
                            external_decls = EmittedCode::default();
                            if ng_module_metadata.id.is_some() {
                                statements = statements.split_last().map_or(&[], |(_, rest)| rest);
                            }
                        }
                        for stmt in statements {
                            external_decls.push_line(&emitter.statement(stmt));
                        }

                        // The partial declaration of a component of another
                        // file that this module declares has no
                        // `dependencies`, which ngtsc fills with the module's
                        // scope from the whole program (#655). This file names
                        // the component, so it sets its scope at runtime, when
                        // cross-file analysis reads all of it.
                        #[cfg(feature = "cross_file_elision")]
                        if matches!(options.compilation_mode, crate::CompilationMode::Partial)
                            && options.resolve_imported_values
                            && let Some(analyzer) = &cross_file_analyzer
                        {
                            let file = std::path::Path::new(path);
                            let scopes =
                                analyzer.ng_module_component_scopes(file, source, &class_name);
                            let others = scopes.iter().flat_map(|scopes| &scopes.others);
                            // The call reads the component class when this file runs.
                            for scope in others.filter(|scope| !scope.loads_back) {
                                decls_at_end.push('\n');
                                decls_at_end.push_str(&set_component_scope_statement(
                                    allocator,
                                    &scope.component,
                                    &*scope.entries,
                                    &mut file_namespace_registry,
                                ));
                            }
                            if scopes.is_none() {
                                let unread =
                                    analyzer.unread_module_exports(file, source, &class_name);
                                result.diagnostics.extend(unread.iter().map(|name| {
                                    unread_exports_warning(name, &class_name, class.span)
                                }));
                            }
                        }

                        // NgModule: external_decls go AFTER the class (they reference the class name)
                        class_positions.push((class.span, class.body.span.end));
                        class_definitions.insert(
                            class.span,
                            (property_assignments, EmittedCode::default(), external_decls),
                        );
                    }
                } else if let Some(service_decorator) = service_decorator {
                    // Standalone @Service (Angular v22+). Mirrors the standalone-@Injectable
                    // branch below but emits ɵɵdefineService and a deps-less ɵfac.
                    if let Some(service_metadata) =
                        extract_service_metadata(allocator, class, service_decorator, Some(source))
                    {
                        // Track decorator span for removal. Use the resolved
                        // decorator directly so aliased imports
                        // (`import { Service as NgService }`) still get
                        // stripped — re-searching by literal name would miss
                        // them.
                        decorator_spans_to_remove.push(service_decorator.span);
                        // Collect member and constructor parameter decorators (the
                        // class metadata IIFE will pick them up).
                        collect_angular_decorator_spans(
                            class,
                            string_consts,
                            &mut decorator_spans_to_remove,
                        );

                        let type_argument_count =
                            class.type_parameters.as_ref().map_or(0, |tp| tp.params.len() as u32);
                        let definition = generate_service_definition_from_decorator(
                            &allocator,
                            file_namespace_registry.angular_core_ns().as_str(),
                            &service_metadata,
                            type_argument_count,
                            options.compilation_mode,
                            options.angular_version,
                        );

                        let class_name = service_metadata.class_name.to_string();

                        let property_assignments = static_fields([
                            ("ɵfac", emitter.expression(&definition.fac_definition)),
                            ("ɵprov", emitter.expression(&definition.prov_definition)),
                        ]);

                        if in_dts {
                            result.dts_declarations.push(dts_entry(dts::generate_service_dts(
                                dts_core_namespace.as_str(),
                                &service_metadata,
                                type_argument_count,
                                prov_type,
                            )));
                        }

                        let decls_after_class = build_set_class_metadata_decls(
                            &allocator,
                            class,
                            &class_name,
                            options,
                            source,
                            string_consts,
                            import_map,
                            &mut file_namespace_registry,
                            &emitter,
                        );

                        class_positions.push((class.span, class.body.span.end));
                        class_definitions.insert(
                            class.span,
                            (property_assignments, EmittedCode::default(), decls_after_class),
                        );
                    }
                } else if let Some(mut injectable_metadata) = compiled_injectable_metadata(
                    &non_exported,
                    allocator,
                    class,
                    source,
                    string_consts,
                ) {
                    // Standalone @Injectable (no PRIMARY decorator on the class)
                    // We need to compile @Injectable classes to generate ɵprov and ɵfac definitions.
                    // - ɵprov: Provider metadata for Angular's DI system
                    // - ɵfac: Factory function to instantiate the class

                    // Track decorator span for removal
                    if let Some(span) =
                        find_injectable_decorator(&class.decorators, Some(string_consts))
                            .map(|d| d.span)
                    {
                        decorator_spans_to_remove.push(span);
                    }
                    // Collect member and constructor parameter decorators
                    collect_angular_decorator_spans(
                        class,
                        string_consts,
                        &mut decorator_spans_to_remove,
                    );

                    // Resolve namespace imports for constructor deps.
                    if let Some(ref mut deps) = injectable_metadata.deps {
                        resolve_factory_dep_namespaces(
                            &allocator,
                            deps,
                            class,
                            string_consts,
                            import_map,
                            &mut file_namespace_registry,
                        );
                    }

                    // Compile injectable and generate definitions
                    if let Some(definition) = generate_injectable_definition_from_decorator(
                        &allocator,
                        file_namespace_registry.angular_core_ns().as_str(),
                        &injectable_metadata,
                        options.compilation_mode,
                        options.angular_version,
                    ) {
                        let class_name = injectable_metadata.class_name.to_string();

                        // ES2022 style: static fields INSIDE the class body
                        let property_assignments = static_fields([
                            ("ɵfac", emitter.expression(&definition.fac_definition)),
                            ("ɵprov", emitter.expression(&definition.prov_definition)),
                        ]);

                        // Generate .d.ts type declaration for this injectable
                        let type_argument_count =
                            class.type_parameters.as_ref().map_or(0, |tp| tp.params.len() as u32);
                        if in_dts {
                            result.dts_declarations.push(dts_entry(dts::generate_injectable_dts(
                                dts_core_namespace.as_str(),
                                &injectable_metadata,
                                type_argument_count,
                                prov_type,
                            )));
                        }

                        // Emit setClassMetadata for TestBed support.
                        let decls_after_class = build_set_class_metadata_decls(
                            &allocator,
                            class,
                            &class_name,
                            options,
                            source,
                            string_consts,
                            import_map,
                            &mut file_namespace_registry,
                            &emitter,
                        );

                        class_positions.push((class.span, class.body.span.end));
                        class_definitions.insert(
                            class.span,
                            (property_assignments, EmittedCode::default(), decls_after_class),
                        );
                    }
                }
            }
        } else {
            result.diagnostics.extend(ctor_errors(true));
        }
    }

    string_consts.soften_left_out_errors(&mut result.diagnostics);
    report_circular(&mut result.diagnostics, &parser_ret.program, &string_consts);
    let unread = string_consts.take_unread().into_iter().map(OxcDiagnostic::from);
    result
        .diagnostics
        .extend(unread.map(|warning| warning.with_severity(oxc_diagnostics::Severity::Warning)));

    // The update is written: nothing reads the code of the file.
    if is_update {
        return result;
    }

    // What uses a class whose decorator failed can come before it in the file.
    if failed.is_empty() && !found_failed.is_empty() && declared_classes.len() > 1 {
        let failed = std::rc::Rc::new(found_failed);
        let resources = resolved_resources;
        return transform_angular_file_aot(
            allocator, path, source, options, resources, None, failed,
        );
    }

    // The analyzer counts an Angular constructor parameter decorator, and the Angular decorator of a `declare`
    // property, as removed on every class with an Angular class decorator. One the walk above left in place (a
    // component whose template is missing, a constructor other than the implementation, a nested class it skipped)
    // keeps what it references.
    let mut separators = std::vec::Vec::new();
    {
        let stripped: rustc_hash::FxHashSet<Span> =
            decorator_spans_to_remove.iter().copied().collect();
        let mut kept = DecoratorIdentifiers::default();
        for declared in &declared_classes {
            let class = declared.class;
            separate_members(
                source,
                class,
                |span| stripped.contains(&span),
                class_definitions.contains_key(&class.span),
                &mut separators,
            );
            for element in &class.body.body {
                let decorators: std::vec::Vec<_> = match element {
                    oxc_ast::ast::ClassElement::MethodDefinition(method)
                        if method.kind == oxc_ast::ast::MethodDefinitionKind::Constructor =>
                    {
                        method
                            .value
                            .params
                            .items
                            .iter()
                            .flat_map(|param| &param.decorators)
                            .filter(|decorator| {
                                crate::directive::angular_param_decorator(
                                    decorator,
                                    Some(&string_consts),
                                )
                                .is_some()
                            })
                            .collect()
                    }
                    oxc_ast::ast::ClassElement::PropertyDefinition(prop) if prop.declare => prop
                        .decorators
                        .iter()
                        .filter(|decorator| {
                            crate::directive::angular_member_decorator(
                                decorator,
                                Some(&string_consts),
                            )
                            .is_some()
                        })
                        .collect(),
                    _ => continue,
                };
                for decorator in decorators {
                    if !stripped.contains(&decorator.span) {
                        oxc_ast_visit::Visit::visit_decorator(&mut kept, decorator);
                    }
                }
            }
        }
        for name in kept.0 {
            import_elision_mut.preserve(name);
        }
    }

    // 5. Generate output code using span-based edits from the original AST.
    // All edits reference positions in the original source and are applied in one pass.

    // 5a. Import elision edits (collected first for namespace insert position check)
    // ngtsc removes the import of a class `@defer` loads with a dynamic
    // `import()` when `@Component.deferredImports` is the only place the file
    // names it (`DeferredSymbolTracker`). Where ngtsc reports that the import
    // is still needed (`DEFERRED_DEPENDENCY_IMPORTED_EAGERLY`), it is kept.
    for (name, mentions) in &explicitly_deferred_imports {
        if import_elision_mut.value_reference_count(name) == Some(*mentions) {
            import_elision_mut.elide(Ident::from_in(name.as_str(), allocator));
        }
    }
    // An import whose reads were all inlined, or that names only types with
    // no value: a `jit: true` class's downleveled output does not name it
    // either (`1 /* D.A */`, `type: undefined`).
    // An import with no value use that the elision removes already is not
    // looked up: dropping it changes nothing, so its file isn't read.
    #[cfg(feature = "cross_file_elision")]
    if let (Some(reads), Some(analyzer)) = (&mut imported_enum_reads, &cross_file_analyzer) {
        for name in import_elision_mut.kept_for_type_keys() {
            if !verbatim_module_syntax && reads.names_const_enum(analyzer, path, &name) {
                import_elision_mut.force_elide(name);
            }
        }
        reads.drop_valueless(analyzer, path, |name| {
            !verbatim_module_syntax && !import_elision_mut.should_elide(name)
        });
        for name in &reads.dropped_imports {
            import_elision_mut.force_elide(Ident::from_in(name.as_str(), allocator));
        }
        import_elision_mut.elide_exports(std::mem::take(&mut reads.dropped_exports));
    }
    let elision_edits = import_elision_edits(source, &parser_ret.program, &import_elision_mut);

    // 5b. Namespace import insertion
    // Must be computed before merging other edits, since we need to check if the
    // insert position falls inside an import elision edit span.
    //
    // jit-forced classes additionally need TypeScript's `__decorate`/`__param`, the
    // `@angular/core` namespace for synthesized signal-API propDecorators, and
    // the `angular:jit:*` resource imports — same as `transform_angular_file_jit`.
    // The helpers get local names no identifier of the file uses, so a file
    // that already imports `__decorate` gets `__decorate as __decorate_1`,
    // like TypeScript's `importHelpers`.
    let mut additional_imports = String::new();
    let mut jit_needs_core_ns = false;
    // Unless TypeScript lowers all of them.
    if let Some(helpers) = &jit_helpers {
        let helper_uses = JitHelperUses::of(&jit_classes);
        if imports_helpers(options, path) {
            additional_imports.push_str(&helpers.tslib_import(helper_uses));
        } else {
            jit_edits.push(JitHelperNames::declarations_edit(
                &helpers.declarations(helper_uses),
                source,
                &parser_ret.program,
            ));
        }
    }
    if !jit_classes.is_empty() {
        let (core_namespace, core_namespace_imported) = jit_core_namespace.unwrap_or_else(|| {
            jit_angular_core_namespace(&parser_ret.program, allocator, options.angular_version)
        });
        jit_needs_core_ns = !core_namespace_imported
            && jit_classes_need_angular_core_namespace(&jit_classes, core_namespace.as_str());
        // The `@angular/core` import itself is emitted by the namespace
        // registry below under whatever alias the file allows (`i0` or a
        // uniquified `i0_1`, ...), for every alias shape.
        for (import_name, specifier) in &jit_resource_imports {
            additional_imports.push_str(&jit_resource_import(import_name, specifier));
        }
    }

    // With every class of the file compiled, it is known whether the scope of an NgModule is only
    // for JIT.
    #[cfg(feature = "cross_file_elision")]
    if let Some(analyzer) = &cross_file_analyzer {
        let file = std::path::Path::new(path);
        // The classes that need what their `imports` export at run time.
        let mut readers = runtime_components;
        for module in static_modules {
            let scopes = analyzer.ng_module_component_scopes(file, source, &module.name);
            let is_static = scopes.as_ref().is_some_and(|scopes| {
                scopes.is_whole && !scopes.own.iter().any(|name| readers.contains(name))
            }) && analyzer.knows_exports(file, source, &module.name);
            // Of the components whose files load this one.
            let mut late = LateScope::default();
            // It is the same for all of them.
            let mut module_scope = None;
            for scope in scopes.iter().flat_map(|scopes| &scopes.others) {
                let module_scope =
                    module_scope.get_or_insert_with(|| ModuleScope::new(&scope.entries));
                let template = analyzer.component_template(&scope.declaration);
                let nodes_allocator = Allocator::default();
                let nodes = template.as_ref().and_then(|template| {
                    template_nodes(&nodes_allocator, template, path, None, None, options)
                });
                let used = match &nodes {
                    Some(nodes) => module_scope.used(nodes),
                    None => scope.entries.iter().collect(),
                };
                // Without a scope, it has none.
                if used.is_empty() {
                    continue;
                }
                if scope.loads_back {
                    late.add(&scope.component, used);
                    continue;
                }
                decls_at_end.push('\n');
                decls_at_end.push_str(&set_component_scope_statement(
                    allocator,
                    &scope.component,
                    used,
                    &mut file_namespace_registry,
                ));
            }
            if is_static && !late.components.is_empty() {
                decls_at_end.push('\n');
                decls_at_end.push_str(&late.statement(
                    allocator,
                    &module.name,
                    &mut file_namespace_registry,
                ));
            }
            if let Some((.., statements)) = class_definitions.get_mut(&module.class) {
                statements.push_line(if is_static { &module.jit_scope } else { &module.scope });
            }
            if !is_static {
                let (_, unread) = analyzer.imported_exports(file, source, &module.name);
                result.diagnostics.extend(
                    unread
                        .iter()
                        .map(|name| unread_exports_warning(name, &module.name, module.class)),
                );
                readers.push(module.name);
            }
        }
        let mut set_modules = Vec::new();
        for reader in &readers {
            for module in analyzer.imported_exports(file, source, reader).0 {
                if set_modules.contains(&module.module) {
                    continue;
                }
                set_modules.push(module.module.clone());
                decls_at_end.push('\n');
                decls_at_end.push_str(&set_module_exports_statement(
                    allocator,
                    &module,
                    &mut file_namespace_registry,
                ));
            }
        }
    }

    // The registry's `import * as i0` (and any `i1…` aliases) is only emitted
    // when something references it: compiled definitions, or ɵfac/ɵprov on a
    // jit-forced class, or synthesized `{ns}.*` propDecorators.
    let emit_ns_imports =
        !class_definitions.is_empty() || jit_emitted_i0_statics || jit_needs_core_ns;
    if emit_ns_imports {
        additional_imports.push_str(&file_namespace_registry.generate_import_statements());
    }
    // Past the imports: where the added imports go, and the file-level
    // declarations of every class.
    let after_imports =
        AfterImports::new(source, find_last_import_end(&parser_ret.program.body), &elision_edits);
    let ns_edit = (!additional_imports.is_empty()
        && (!class_definitions.is_empty() || !jit_classes.is_empty()))
    .then(|| after_imports.insert(additional_imports).with_priority(10));

    // 5c. Merge all edits
    let mut edits: Vec<Edit> = elision_edits;

    // jit-forced class downleveling (decorator removal, `let X = class X`
    // restructuring, __decorate calls) — same edits the JIT path emits.
    edits.append(&mut jit_edits);

    // Decorator removal edits
    edits.append(&mut separators);
    remove_decorators(source, decorator_spans_to_remove, &mut edits);

    let has_ns_edit = ns_edit.is_some();
    edits.extend(ns_edit);

    // 5d. Class definition insertion edits. Every class's constants and child
    // view functions go after the imports, joined into one edit in the order
    // the classes compiled, as ngtsc declares its constant pool's statements.
    let mut decls_after_imports = EmittedCode::default();
    for (class_span, class_body_end) in &class_positions {
        if let Some((property_assignments, decls_before_class, decls_after_class)) =
            class_definitions.get(class_span)
        {
            // Static fields inside class body (before closing `}`)
            if !property_assignments.is_empty() {
                let fields = property_assignments.between("\n", "\n");
                edits.push(Edit::insert_code(class_body_end - 1, fields));
            }

            // Constants/child views after the imports
            if !decls_before_class.is_empty() {
                decls_after_imports.push_code(decls_before_class);
                decls_after_imports.push_str("\n");
            }

            // Debug info/class metadata/HMR after the class
            if !decls_after_class.is_empty() && !without_statements.contains(class_span) {
                let insert =
                    Edit::insert_code(*class_body_end, decls_after_class.between("\n", ""));
                edits.push(insert.with_priority(AFTER_CLASS_PRIORITY));
            }
        }
    }
    if !decls_at_end.is_empty() {
        edits.push(Edit::insert(parser_ret.program.span.end, decls_at_end));
    }
    if !decls_after_imports.is_empty() {
        // ngtsc moves the imports above the rest of the file. Imports load
        // before the module body runs anyway, so a statement ahead of the
        // last import only needs the declarations before it.
        // A decorator a class keeps comes before `export`, outside the
        // statement's span.
        let first_statement = parser_ret
            .program
            .body
            .iter()
            .find(|stmt| !matches!(stmt, Statement::ImportDeclaration(_)))
            .map(|stmt| {
                let class = match stmt {
                    Statement::ClassDeclaration(class) => Some(&**class),
                    Statement::ExportDeclaration(export) => match &export.declaration {
                        Declaration::ClassDeclaration(class) => Some(&**class),
                        _ => None,
                    },
                    Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                        ExportDefaultDeclarationKind::ClassDeclaration(class) => Some(&**class),
                        _ => None,
                    },
                    _ => None,
                };
                class
                    .and_then(|class| class.decorators.first())
                    .map_or(stmt.span().start, |first| first.span.start.min(stmt.span().start))
            });
        let start = first_statement
            .map_or(after_imports.position, |start| start.min(after_imports.position));
        let is_first = start == after_imports.position && !has_ns_edit;
        if is_first && after_imports.needs_line_break {
            decls_after_imports = decls_after_imports.between("\n", "");
        }
        edits.push(Edit::insert_code(start, decls_after_imports));
    }

    // 5e. TDZ-safe hoisting of top-level bindings referenced by decorator
    // metadata but declared after the decorated class. Without this, the
    // emitted `ɵcmp` static field's `ɵɵProvidersFeature` would evaluate the
    // reference at class-definition time and throw `ReferenceError`. See
    // issue #287.
    //
    // The hoister resolves identifier references through `oxc_semantic` (the
    // file-level model built after parsing) so a nested-scope shadow of a
    // top-level name can't be mistaken for the top-level binding itself.
    //
    // Gate the hoist behind a cheap top-level scan: a real Angular codebase
    // contains plenty of plain `.ts` helpers, type-only modules, and services
    // without `@Injectable` that we route through this function, and for
    // those there is nothing to hoist.
    if program_has_angular_decorated_class(&parser_ret.program, &import_map, &string_consts) {
        edits.extend(collect_hoist_edits(
            &parser_ret.program,
            source,
            &semantic,
            &import_map,
            &string_consts,
        ));
    }

    // 5f. The constructors that Angular's runtime compiler reads as inherited
    // ones, where the transform that strips the types lowers class fields.
    edits.extend(inherited_constructor_edits(
        &parser_ret.program,
        &string_consts,
        options,
        path,
        #[cfg(feature = "cross_file_elision")]
        cross_file_analyzer.as_ref(),
    ));

    // 5g. The signal `debugName` edits of the text the file keeps.
    let debug_name_edits = debug_names_scope.finish().into_file_edits(source, &edits);
    edits.extend(debug_name_edits);

    // Members can reference namespace aliases the `.d.ts` registry assigned
    // to other modules (`typeof i1.SomeDirective` for host directives and
    // NgModule lists). Record each referenced alias's module so the
    // consumer emits the matching `import * as <alias> from "<module>"` in
    // the `.d.ts` — what upstream's `IvyDeclarationDtsTransform`
    // `ImportManager` adds when a declaration references an external type.
    if !result.dts_declarations.is_empty() {
        let module_by_alias: IndexMap<String, String> = dts_namespace_registry
            .get_all_modules()
            .into_iter()
            .map(|(module, alias)| (alias.as_str().to_string(), module.as_str().to_string()))
            .collect();
        for declaration in &mut result.dts_declarations {
            for (alias, module) in &module_by_alias {
                // `i1.Dep`, or `i1["s-dir"]` for an export named by a string.
                if declaration.members.contains(&format!("{alias}."))
                    || declaration.members.contains(&format!("{alias}["))
                {
                    declaration.namespace_imports.insert(alias.clone(), module.clone());
                }
            }
        }
    }

    // Apply all edits in one pass
    if options.sourcemap {
        let (code, map) = apply_edits_with_map_files(source, edits, path, &map_files);
        result.code = code;
        result.map = map;
    } else {
        result.code = apply_edits(source, edits);
    }

    // Files read to resolve imported metadata values become watch
    // dependencies, like template/style URLs — only when the option that
    // asked for those reads is on.
    #[cfg(feature = "cross_file_elision")]
    if options.resolve_imported_values
        && let Some(analyzer) = &cross_file_analyzer
    {
        result.dependencies.extend(analyzer.take_value_dependencies());
        // Most of them are in order already.
        result.dependencies.sort();
    }

    // Taken from this parse, for exactly the classes compiled above, so it
    // equals what `component_hmr_fingerprint` gives for this source and
    // these class names.
    if options.hmr {
        let fingerprint = if parsed_cleanly {
            super::hmr_fingerprint::hmr_fingerprint_of_classes(
                &declared_classes,
                source,
                &string_consts,
                |name| hmr_components.iter().any(|compiled| compiled.class_name == name),
            )
        } else {
            super::component_hmr_fingerprint(allocator, path, source, &[])
        };
        for component in &mut hmr_components {
            let index =
                fingerprint.components.iter().position(|name| *name == component.class_name);
            component.fingerprint =
                index.map(|at| fingerprint.component_fingerprints[at].clone()).unwrap_or_default();
        }
        result.hmr_components = hmr_components;
        result.hmr_fingerprint = Some(fingerprint.fingerprint);
    }

    result
}

/// What a compiled component has that an HMR update can change.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HmrComponent {
    /// The class name.
    pub class_name: String,
    /// The hash of its templates and styles, as written (see
    /// [`super::ComponentHmrFingerprint::component_fingerprints`]). Only a
    /// component with another one than before needs an update.
    pub fingerprint: String,
    /// Its `templateUrl`, as written.
    pub template_url: Option<String>,
    /// Its `styleUrl` / `styleUrls` entries, then the `href` of each stylesheet
    /// `<link>` in its template, as written.
    pub style_urls: Vec<String>,
}

/// Result of full component compilation including ɵcmp/ɵfac.
struct FullCompilationResult<'a> {
    /// Whether it finds its directives and pipes at run time in spite of
    /// [`TransformOptions::static_dependencies`].
    #[cfg_attr(not(feature = "cross_file_elision"), expect(dead_code))]
    resolves_at_runtime: bool,

    /// The diagnostics that stop nothing.
    warnings: Vec<OxcDiagnostic>,

    /// Compiled template function as JavaScript, for HMR template updates.
    /// `None` when HMR is off (nothing reads it then), for an HMR update
    /// compile (see `hmr_update`) and in partial mode.
    template_js: Option<String>,

    /// ɵcmp definition as JavaScript.
    cmp_js: EmittedCode,

    /// ɵfac factory function as JavaScript.
    fac_js: EmittedCode,

    /// Additional declarations (child view functions, constants).
    declarations_js: EmittedCode,

    /// Where the template's text is, for the source map.
    template_positions: TemplatePositions,

    /// The names the definitions read, if HMR is enabled.
    hmr_reads: Option<HmrReads<'a>>,

    /// Class debug info statement (for dev mode runtime errors).
    /// Wrapped in ngDevMode guard: `(() => { (typeof ngDevMode === "undefined" || ngDevMode) && i0.ɵsetClassDebugInfo(...); })();`
    class_debug_info_js: Option<EmittedCode>,

    /// The next constant pool index to use for the next component.
    /// This is used to share pool state across multiple components in the same file.
    next_pool_index: u32,

    /// The ng-content selectors found in the template (e.g., `["*", ".header"]`).
    ng_content_selectors: Vec<String>,

    /// `true` when the parsed template contains at least one `@defer` block.
    ///
    /// Used by the caller to gate `setClassMetadataAsync` emission: a component
    /// can declare `deferredImports: [...]` without actually using `@defer` in
    /// its template (e.g., during development before the block is wired up).
    /// In that case Angular's runtime needs neither the lazy resolver nor the
    /// async metadata callback, and emitting them would leave dead
    /// `import(...)` calls in the output.
    has_defer_block: bool,

    /// Local names of `@Component.imports` entries moved to the `@defer`
    /// resolver because the template matches them only inside `@defer`
    /// blocks (#313). The caller removes their static imports.
    implicitly_deferred_imports: Vec<String>,

    /// The `@Component.deferredImports` classes `@defer` loads with a dynamic
    /// `import()`, once per time the decorator names them. The caller removes
    /// an import the file references only there.
    explicitly_deferred_imports: Vec<String>,

    /// Resolvable-URL stylesheet `<link>`s the template's preparser collected
    /// (upstream `_extractTemplateStyleUrls`). The caller records them as
    /// watch dependencies like decorator `styleUrls`.
    template_style_urls: Vec<String>,

    /// Template link URLs missing from `resolved_resources` — non-fatal like
    /// a missing decorator `styleUrl`: the caller surfaces
    /// COMPONENT_RESOURCE_NOT_FOUND in the result diagnostics.
    missing_link_urls: Vec<String>,

    /// The template's `<style>` elements `options.processed_styles` does not have.
    unprocessed_styles: Vec<InlineStyle>,

    /// The template fields of the ɵcmp, for an HMR update compile only.
    hmr_update: Option<HmrUpdateParts>,

    /// The ɵcmp `cmp_js` was emitted from, kept when its styles hold a long
    /// string inline that a later component of the file may share.
    cmp_definition: Option<OutputExpression<'a>>,

    /// The long styles an earlier component of the file has inline that this
    /// one shared: the caller declares each before that component and points
    /// its ɵcmp at the constant.
    inherited_fixups: Vec<InheritedFixup<'a>>,
}

/// What an HMR update module needs from a component's full compile: the
/// definition fields its template decides, as emitted in the ɵcmp.
struct HmrUpdateParts {
    template_js: String,
    /// The template's constant declarations (child view functions, pooled
    /// constants) the fields refer to.
    declarations_js: String,
    consts_js: Option<String>,
    decls: u32,
    vars: u32,
    ng_content_selectors_js: Option<String>,
    /// The ɵcmp's `styles`.
    styles: Vec<String>,
    /// Whether the template adds `ɵɵAnimationsFeature()` to the ɵcmp.
    animations_feature: bool,
}

/// Read the `declarations`, `imports` and `exports` of the NgModule
/// `class` like ngtsc (see `ng_module::module_with_providers`), and set
/// whether its lists are wrapped in `() => [...]`. In `partial` mode, the
/// declaration lists what they give. In full mode, so does
/// `ɵɵsetNgModuleScope`, for each list whose entries were all read; any
/// other list stays as written (the runtime flattens it). With cross-file
/// analysis, a name of another file is read too, and a class found there
/// is named through a namespace import of `registry`, like
/// `ɵɵsetComponentScope` names classes. Anything unread keeps its old
/// output. Gives the lists read, for the `.d.ts`.
#[expect(clippy::too_many_arguments)]
fn resolve_ng_module_lists<'a>(
    allocator: &'a Allocator,
    program: &'a Program<'a>,
    class: &'a oxc_ast::ast::Class<'a>,
    metadata: &mut crate::ng_module::NgModuleMetadata<'a>,
    string_consts: &crate::directive::StringConsts<'a>,
    nested: Option<NestedNames<'_>>,
    import_map: &ImportMap<'_>,
    import_elision: &ImportElisionAnalyzer<'_>,
    #[cfg(feature = "cross_file_elision")] analyzer: Option<(&CrossFileAnalyzer, &str, &str)>,
    registry: &mut NamespaceRegistry<'a>,
    partial: bool,
) -> Option<crate::ng_module::module_with_providers::ModuleLists> {
    #[cfg(feature = "cross_file_elision")]
    use crate::ng_module::module_with_providers::{Answer, Question, ResolveImported};
    use crate::ng_module::module_with_providers::{Binding, ListKey, read_module_lists};
    // Gives the closure the signature for every lifetime of its question.
    #[cfg(feature = "cross_file_elision")]
    fn resolver<F>(f: F) -> F
    where
        F: Fn(&Question<'_>) -> Option<Answer>,
    {
        f
    }
    let binding = |name: &str| match import_map.get(&Ident::from(name)) {
        Some(info) if info.is_type_only => Binding::Other,
        Some(info) if !info.is_named_import => Binding::Namespace,
        Some(_) => Binding::Import { kept: !import_elision.should_elide(name) },
        None => Binding::Other,
    };
    #[cfg(feature = "cross_file_elision")]
    let resolve = analyzer.map(|(analyzer, path, source)| {
        resolver(move |question| {
            analyzer.read_imported_ref(std::path::Path::new(path), source, question)
        })
    });
    #[cfg(feature = "cross_file_elision")]
    let resolve_imported = resolve.as_ref().map(|resolve| resolve as ResolveImported<'_>);
    #[cfg(not(feature = "cross_file_elision"))]
    let resolve_imported = None;
    let lists = read_module_lists(
        program,
        class,
        string_consts,
        metadata.contains_forward_decls,
        nested,
        binding,
        resolve_imported,
    )?;
    metadata.contains_forward_decls = lists.wrap;
    // In the order ngtsc lists them (bootstrap, declarations, imports,
    // exports), so namespaces are numbered like ngtsc's. In full mode this
    // comes after the factory and before ɵinj, as in ngtsc.
    let mut namespace_of =
        |specifier: &str| registry.get_or_assign(&Ident::from(allocator.alloc_str(specifier)));
    let mut emit = |key: ListKey, written: &Option<_>| {
        // A full-mode list with an unread entry stays as written, and takes
        // no namespace. So does `bootstrap`, which the runtime doesn't flatten.
        if lists.is_complete(key) || (partial && !matches!(key, ListKey::Bootstrap)) {
            lists.emit(allocator, key, written.as_ref(), &mut namespace_of)
        } else {
            None
        }
    };
    metadata.partial_bootstrap = emit(ListKey::Bootstrap, &None);
    metadata.partial_declarations = emit(ListKey::Declarations, &metadata.declarations_scope_expr);
    metadata.partial_imports = emit(ListKey::Imports, &metadata.imports_scope_expr);
    metadata.partial_exports = emit(ListKey::Exports, &metadata.exports_scope_expr);
    if !partial {
        if metadata.partial_declarations.is_some() {
            metadata.declarations_scope_expr = None;
        }
        if metadata.partial_imports.is_some() {
            metadata.imports_scope_expr = None;
        }
        if metadata.partial_exports.is_some() {
            metadata.exports_scope_expr = None;
        }
    }
    Some(lists)
}

/// A warning for each entry in the lists of the NgModule `class_name` that could not be read: its
/// declaration file does not list what it gives. A name that the file imports is mostly a class,
/// and listed as one. Without `reads_files`, there is no warning for a name.
fn unread_entry_warnings<'s>(
    lists: &'s crate::ng_module::module_with_providers::ModuleLists,
    class_name: &'s str,
    source: &'s str,
    reads_files: bool,
    import_map: &'s ImportMap<'_>,
) -> impl Iterator<Item = OxcDiagnostic> + 's {
    use crate::ng_module::module_with_providers::ListKey;
    let fields = [
        (ListKey::Declarations, "declarations"),
        (ListKey::Imports, "imports"),
        (ListKey::Exports, "exports"),
    ];
    fields.into_iter().flat_map(move |(key, field)| {
        let unread = lists.unread(key).filter(move |(_, name)| reads_files || name.is_none());
        unread.map(move |(span, name)| {
            let entry = shortened(span.source_text(source));
            let is_listed = name.is_some_and(|name| {
                let import = import_map.get(&Ident::from(name));
                import.is_some_and(|import| import.is_named_import && !import.is_type_only)
            });
            OxcDiagnostic::warn(format!(
                "Could not read what '{entry}' in '@NgModule.{field}' of '{class_name}' is."
            ))
            .with_help(if is_listed {
                "The declaration file lists it as one class."
            } else {
                "The declaration file does not list the classes that it gives."
            })
            .with_label(span)
        })
    })
}

/// A warning for the NgModule `import` that the NgModule `class_name` imports: what it exports could
/// not be read, so that no component of `class_name` has a scope.
#[cfg(feature = "cross_file_elision")]
fn unread_exports_warning(import: &str, class_name: &str, span: Span) -> OxcDiagnostic {
    OxcDiagnostic::warn(format!(
        "Could not read what '{import}' in '@NgModule.imports' of '{class_name}' exports."
    ))
    .with_help(format!(
        "The components that '{class_name}' declares will not find the directives and pipes that \
         their templates use."
    ))
    .with_label(span)
}

/// `code` for a message: its first line, if that is not too long.
fn shortened(code: &str) -> String {
    const LONGEST: usize = 60;
    let line = code.lines().next().unwrap_or_default();
    let start: String = line.chars().take(LONGEST).collect();
    if start.len() == code.len() { start } else { format!("{}...", start.trim_end()) }
}

/// An NgModule whose components may all list their dependencies, which is known after all classes
/// of the file.
#[cfg(feature = "cross_file_elision")]
struct StaticModule {
    class: Span,
    name: String,
    /// The `ɵɵsetNgModuleScope` that its components need at run time.
    scope: EmittedCode,
    /// The one for JIT only.
    jit_scope: EmittedCode,
}

/// How the file writes `name`, with the module it comes from imported as a namespace.
#[cfg(feature = "cross_file_elision")]
fn namespaced<'a>(
    allocator: &'a Allocator,
    name: &ImportedName,
    registry: &mut NamespaceRegistry<'a>,
) -> String {
    match name {
        ImportedName::Local(name) => name.clone(),
        ImportedName::Module { specifier, name } => {
            let namespace = registry.get_or_assign(&Ident::from(allocator.alloc_str(specifier)));
            format!("{namespace}.{name}")
        }
    }
}

/// `i0.ɵɵsetComponentScope(Cmp, () => [directives], () => [pipes]);` for the
/// scope `entries`, with the modules its classes come from imported as namespaces.
/// The lists are read when the component first renders: a module in an
/// import cycle with this file may not have run yet.
#[cfg(feature = "cross_file_elision")]
fn set_component_scope_statement<'a, 's>(
    allocator: &'a Allocator,
    component: &ImportedName,
    entries: impl IntoIterator<Item = &'s ScopeEntry>,
    registry: &mut NamespaceRegistry<'a>,
) -> String {
    let component = namespaced(allocator, component, registry);
    let mut directives = Vec::new();
    let mut pipes = Vec::new();
    for entry in entries {
        let list = match entry.kind {
            ScopeKind::Pipe { .. } => &mut pipes,
            _ => &mut directives,
        };
        list.push(namespaced(allocator, &entry.name, registry));
    }
    format!(
        "{}.ɵɵsetComponentScope({component}, () => [{}], () => [{}]);",
        registry.angular_core_ns(),
        directives.join(", "),
        pipes.join(", ")
    )
}

/// What the components of an NgModule use of its scope when the file of each may run after that of
/// the NgModule. The runtime reads the lists of an NgModule when it first needs one, so it gets one
/// with only these.
#[cfg(feature = "cross_file_elision")]
#[derive(Default)]
struct LateScope<'s> {
    components: Vec<&'s ImportedName>,
    used: Vec<&'s ImportedName>,
}

#[cfg(feature = "cross_file_elision")]
impl<'s> LateScope<'s> {
    fn add(&mut self, component: &'s ImportedName, used: Vec<&'s ScopeEntry>) {
        self.components.push(component);
        for entry in used {
            if !self.used.contains(&&entry.name) {
                self.used.push(&entry.name);
            }
        }
    }

    /// The call for the NgModule `module`. A class that an NgModule declares belongs to it, so the
    /// used ones are the exports of another.
    fn statement<'a>(
        &self,
        allocator: &'a Allocator,
        module: &str,
        registry: &mut NamespaceRegistry<'a>,
    ) -> String {
        let mut list = |names: &[&ImportedName]| {
            let names: Vec<_> =
                names.iter().map(|name| namespaced(allocator, name, registry)).collect();
            names.join(", ")
        };
        let (components, used) = (list(&self.components), list(&self.used));
        let core = registry.angular_core_ns();
        let define = format!("{{ ɵmod: {core}.ɵɵdefineNgModule({{ type: {module}");
        format!(
            "{core}.ɵɵsetNgModuleScope({define} }}) }}, {{ declarations: () => [{components}], \
             imports: () => [{define}, exports: () => [{used}] }}) }}] }});"
        )
    }
}

/// `i1.Module.ɵmod.exports = () => [i1.Dir, i1.Pipe];`: what the linker leaves out, for a component
/// that finds its directives and pipes at run time.
#[cfg(feature = "cross_file_elision")]
fn set_module_exports_statement<'a>(
    allocator: &'a Allocator,
    ModuleExports { module, exports }: &ModuleExports,
    registry: &mut NamespaceRegistry<'a>,
) -> String {
    let module = namespaced(allocator, module, registry);
    let exports: Vec<_> =
        exports.iter().map(|class| namespaced(allocator, class, registry)).collect();
    format!("{module}.ɵmod.exports = () => [{}];", exports.join(", "))
}

/// What [`imported_type_ends`] found for the constructor parameter types of
/// a file, each as written.
#[cfg(feature = "cross_file_elision")]
#[derive(Default)]
pub struct ImportedTypeEnds<'a> {
    /// The types that end at a `const enum`.
    const_enums: rustc_hash::FxHashSet<Vec<Ident<'a>>>,
    /// The types with no value: an interface or type alias.
    no_values: rustc_hash::FxHashSet<Vec<Ident<'a>>>,
    /// The types written through the file's own import.
    reused: rustc_hash::FxHashSet<Vec<Ident<'a>>>,
    /// The names of imports that a class, by its start, can't read.
    hidden: rustc_hash::FxHashSet<(u32, Ident<'a>)>,
}

#[cfg(feature = "cross_file_elision")]
impl<'a> ImportedTypeEnds<'a> {
    pub(crate) fn record(
        self,
        consts: crate::directive::StringConsts<'a>,
    ) -> crate::directive::StringConsts<'a> {
        consts
            .with_imported_const_enums(self.const_enums)
            .with_imported_no_values(self.no_values)
            .with_reused_imports(self.reused, self.hidden)
    }
}

/// The constructor parameter types of `classes` (`kc: KeyCodes`,
/// `k.KeyCodes`, `NS.Inner`, after `T | null` narrowing) that start at an
/// import and that `analyzer` follows to a `const enum`, to a name with no
/// value or, with `reuse_in` (the file's scoping), to a value the file's own
/// import can name: compiler-cli's `isReusableImport` and `hasValueExport`.
/// That import has to be what its name means at the class, and not a name the
/// factory binds (`<Class>_Factory`, `__ngFactoryType__`). Also sets
/// [`ImportInfo::is_const_enum`] on an import used as the whole type of a
/// `const enum`. A type-only import is looked up too: its `type:` is
/// `undefined` anyway, but NG2003 then says the type has no value, as
/// ngtsc's `typeToValue` does.
#[cfg(feature = "cross_file_elision")]
pub(crate) fn imported_type_ends<'a>(
    classes: &[crate::util::DeclaredClass<'_, 'a>],
    import_map: &mut ImportMap<'a>,
    analyzer: &CrossFileAnalyzer,
    path: &str,
    reuse_in: Option<&oxc_semantic::Scoping>,
) -> ImportedTypeEnds<'a> {
    use super::cross_file_elision::PathEnd;
    let mut checked: rustc_hash::FxHashSet<Vec<Ident<'a>>> = rustc_hash::FxHashSet::default();
    let mut ends = ImportedTypeEnds::default();
    for site in classes {
        let Some(ctor) = crate::util::find_constructor(site.class) else { continue };
        // With no decorator on the class or a parameter, nothing reads the
        // parameter types (ngtsc emits nothing for such a class), so don't
        // read other files for them.
        if site.class.decorators.is_empty()
            && ctor.value.params.items.iter().all(|param| param.decorators.is_empty())
        {
            continue;
        }
        for param in &ctor.value.params.items {
            let Some(type_path) = param
                .type_annotation
                .as_ref()
                .and_then(|annotation| {
                    crate::class_metadata::param_type_reference(&annotation.type_annotation)
                })
                .and_then(|type_ref| crate::class_metadata::entity_path(&type_ref.type_name))
            else {
                continue;
            };
            if let Some(scoping) = reuse_in
                && !names_import_at(scoping, site.class, &type_path[0])
            {
                ends.hidden.insert((site.class.span.start, type_path[0]));
            }
            if !checked.insert(type_path.clone()) {
                continue;
            }
            let Some(info) = import_map.get_mut(&type_path[0]) else { continue };
            // The path in the module: from the export name for a named or
            // default import, from the first member for `import * as k`.
            let mut export_path: Vec<&str> = Vec::with_capacity(type_path.len());
            if info.is_named_import {
                export_path.push(info.imported_name.unwrap_or(type_path[0]).as_str());
            }
            export_path.extend(type_path[1..].iter().map(Ident::as_str));
            if export_path.is_empty() {
                continue;
            }
            let (end, type_only) = analyzer.export_end(
                info.source_module.as_str(),
                &export_path,
                std::path::Path::new(path),
            );
            match end {
                PathEnd::ConstEnum => {
                    if type_path.len() == 1 && !info.is_type_only {
                        info.is_const_enum = true;
                    }
                    ends.const_enums.insert(type_path);
                }
                PathEnd::NoValue => {
                    ends.no_values.insert(type_path);
                }
                PathEnd::Value if reuse_in.is_some() && !type_only && !info.is_type_only => {
                    ends.reused.insert(type_path);
                }
                PathEnd::Value | PathEnd::Unknown => {}
            }
        }
    }
    ends
}

/// Whether the import `name` is what its name means in `class`'s factory
/// (compiler-cli's `isReusableImport`).
#[cfg(feature = "cross_file_elision")]
fn names_import_at(
    scoping: &oxc_semantic::Scoping,
    class: &oxc_ast::ast::Class<'_>,
    name: &str,
) -> bool {
    if matches!(name, "__ngFactoryType__" | "__ngConditionalFactory__")
        || class
            .id
            .as_ref()
            .is_some_and(|id| name.strip_suffix("_Factory") == Some(id.name.as_str()))
    {
        return false;
    }
    class.scope_id.get().is_some_and(|scope| {
        scoping.find_binding(scope, name.into()) == scoping.get_root_binding(name.into())
    })
}

/// Whether the global `Iterator` has a value under the `lib` and `target`
/// of the project that compiles `path` (see `tsconfig_lib`): the project
/// among `tsconfig_path` and its references that includes the file, as for
/// `paths` (`tsconfig.app.json` under the solution-style `tsconfig.json` of
/// `ng new`). Read only where oxc already reads other files
/// (`resolve_imported_values` or `cross_file_elision`); otherwise `false`,
/// as before, but not known.
#[cfg(feature = "cross_file_elision")]
fn iterator_has_value(
    options: &TransformOptions,
    path: &str,
) -> super::tsconfig_lib::IteratorValue {
    let typescript_6 = strict_by_default(options);
    read_tsconfig(options, path, |tsconfig| {
        super::tsconfig_lib::iterator_has_value(tsconfig, typescript_6)
    })
    .unwrap_or(super::tsconfig_lib::IteratorValue { has_value: false, known: false })
}

/// `read` of the tsconfig of the project that compiles `path`, where oxc
/// reads other files.
#[cfg(feature = "cross_file_elision")]
fn read_tsconfig<T>(
    options: &TransformOptions,
    path: &str,
    read: impl Fn(&std::path::Path) -> T,
) -> Option<T> {
    let tsconfig = options
        .tsconfig_path
        .as_deref()
        .filter(|_| options.resolve_imported_values || options.cross_file_elision)?;
    let project = project_file(path, options)
        .and_then(|file| super::cross_file_elision::project_tsconfig_file(tsconfig, &file));
    Some(read(project.as_deref().unwrap_or(tsconfig)))
}

/// Whether a project that doesn't say so has `strict` types: with TypeScript
/// 6, which Angular 22 needs.
#[cfg(feature = "cross_file_elision")]
fn strict_by_default(options: &TransformOptions) -> bool {
    options.angular_version.is_none_or(|version| version.major >= 22)
}

/// Whether the helpers of lowered decorators come from `tslib` (see
/// [`TransformOptions::import_helpers`]).
fn imports_helpers(options: &TransformOptions, path: &str) -> bool {
    #[cfg(feature = "cross_file_elision")]
    let in_tsconfig = || read_tsconfig(options, path, super::tsconfig_lib::import_helpers);
    #[cfg(not(feature = "cross_file_elision"))]
    let in_tsconfig = || {
        let _ = path;
        None
    };
    options.import_helpers.or_else(in_tsconfig).unwrap_or(false)
}

/// Whether class fields stay class fields in JIT mode (see
/// [`TransformOptions::use_define_for_class_fields`]).
fn uses_define_for_class_fields(options: &TransformOptions, path: &str) -> bool {
    #[cfg(feature = "cross_file_elision")]
    let in_tsconfig =
        || read_tsconfig(options, path, super::tsconfig_lib::use_define_for_class_fields).flatten();
    #[cfg(not(feature = "cross_file_elision"))]
    let in_tsconfig = || {
        let _ = path;
        None
    };
    options.use_define_for_class_fields.or_else(in_tsconfig).unwrap_or(true)
}

/// The edits for the constructors that `tsc` writes, where the transform that
/// strips the types of `program` lowers its class fields.
fn inherited_constructor_edits(
    program: &Program<'_>,
    consts: &crate::directive::StringConsts<'_>,
    options: &TransformOptions,
    path: &str,
    #[cfg(feature = "cross_file_elision")] analyzer: Option<&CrossFileAnalyzer>,
) -> std::vec::Vec<Edit> {
    if !program.source_text.contains("extends") || uses_define_for_class_fields(options, path) {
        return std::vec::Vec::new();
    }
    #[cfg(feature = "cross_file_elision")]
    let has_metadata = analyzer
        .is_some_and(|it| it.emits_decorator_metadata(strict_by_default(options)).is_some());
    #[cfg(not(feature = "cross_file_elision"))]
    let has_metadata = false;
    super::inherited_constructor::inherited_constructor_edits(
        program,
        has_metadata.then_some(consts),
    )
}

/// Whether the decorators of other packages are those of TypeScript, not of
/// JavaScript (see [`TransformOptions::experimental_decorators`]).
fn has_experimental_decorators(options: &TransformOptions, path: &str) -> bool {
    #[cfg(feature = "cross_file_elision")]
    let in_tsconfig =
        || read_tsconfig(options, path, super::tsconfig_lib::experimental_decorators).flatten();
    #[cfg(not(feature = "cross_file_elision"))]
    let in_tsconfig = || {
        let _ = path;
        None
    };
    options.experimental_decorators.or_else(in_tsconfig).unwrap_or(true)
}

/// The compiled file a project's `files` / `include` are matched against:
/// `path`, or its name in `base_dir` when `path` is relative. `None` without
/// a directory to resolve from.
#[cfg(feature = "cross_file_elision")]
fn project_file(path: &str, options: &TransformOptions) -> Option<std::path::PathBuf> {
    let file_path = std::path::Path::new(path);
    let base_dir = options.base_dir.as_deref().or_else(|| file_path.parent())?;
    Some(if file_path.is_absolute() {
        file_path.to_path_buf()
    } else {
        base_dir.join(file_path.file_name().unwrap_or_default())
    })
}

/// The analyzer behind both cross-file features (`cross_file_elision`'s
/// type-only scan and `resolve_imported_values`), resolving modules from
/// `path`'s directory (or `base_dir`) with `tsconfig_path`'s aliases, and
/// reading `file_replacements`' replacements in place of the files they
/// replace.
#[cfg(feature = "cross_file_elision")]
fn new_cross_file_analyzer(path: &str, options: &TransformOptions) -> Option<CrossFileAnalyzer> {
    // The file picks its project among the tsconfig's references.
    project_file(path, options).map(|file| {
        CrossFileAnalyzer::for_compilation(
            &file,
            options.tsconfig_path.as_deref(),
            options.file_replacements.as_ref(),
            options.angular_version,
            options.module_cache.as_ref(),
        )
    })
}

/// `string_consts` with `analyzer`'s import value resolver attached when
/// `resolve_imported_values` is on, so decorator metadata reads a binding
/// imported from another file the way ngtsc's checker does.
#[cfg(feature = "cross_file_elision")]
fn with_imported_values<'a>(
    string_consts: crate::directive::StringConsts<'a>,
    analyzer: Option<&CrossFileAnalyzer>,
    path: &str,
    options: &TransformOptions,
) -> crate::directive::StringConsts<'a> {
    match analyzer {
        Some(analyzer) if options.resolve_imported_values => string_consts.with_resolver(
            std::rc::Rc::new(analyzer.value_resolver(std::path::PathBuf::from(path))),
        ),
        _ => string_consts,
    }
}

/// The external resources the `@Component` classes of a file name.
#[derive(Debug, Default)]
pub struct ComponentResourceUrls {
    /// Each component's `templateUrl`, as written.
    pub template_urls: Vec<String>,
    /// Each component's `styleUrl` / `styleUrls` entries, as written.
    pub style_urls: Vec<String>,
    /// Each component's `styles` (only from [`extract_component_resources`]):
    /// the ones the transform lists in [`TransformResult::unprocessed_styles`],
    /// without those of a template's `<style>` elements.
    pub inline_styles: Vec<String>,
    /// The files read to resolve an imported URL binding (only with
    /// `resolve_imported_values`), like [`TransformResult::dependencies`].
    pub value_dependencies: Vec<String>,
}

/// Tells whether the value of an import was asked for, which it doesn't know.
#[cfg(feature = "cross_file_elision")]
#[derive(Default)]
struct AskedForImports(std::cell::Cell<bool>);

#[cfg(feature = "cross_file_elision")]
impl AskedForImports {
    fn unknown<T>(&self) -> Option<T> {
        self.0.set(true);
        None
    }
}

/// The methods an evaluation can call first: the others take what these give.
#[cfg(feature = "cross_file_elision")]
impl crate::directive::ImportValueResolver for AskedForImports {
    fn resolve(&self, _module: &str, _name: &str) -> Option<crate::directive::StaticValue> {
        self.unknown()
    }

    fn lacks(&self, _module: &str, _name: &str) -> bool {
        self.0.set(true);
        false
    }

    fn is_module(&self, _module: &str) -> bool {
        self.0.set(true);
        false
    }

    fn module(&self, _module: &str) -> Option<crate::directive::ForeignRef> {
        self.unknown()
    }

    fn module_call(
        &self,
        _module: &str,
        _path: &[&str],
        _modules: bool,
    ) -> Option<crate::ng_module::module_with_providers::OutsideCall> {
        self.unknown()
    }
}

/// The `templateUrl` and `styleUrl(s)` of every `@Component` class in a file:
/// the files a build tool reads and passes to [`transform_angular_file`] as
/// [`ResolvedResources`], keyed by these same strings.
///
/// The URLs are read exactly as the transform reads them — the same
/// evaluation as [`extract_component_metadata`] over the same consts, with the
/// cross-file resolver attached under the same `options`
/// (`resolve_imported_values`, `base_dir`, `tsconfig_path`) — so a URL the
/// transform will look up is never one this skipped (an imported
/// `const TEMPLATE_URL`, say). Only the URL properties are evaluated, and the
/// resolver reads a file only when one of them names an imported binding, so
/// literal URLs cost no cross-file read even when `host` or `styles` are
/// imported. Stylesheet
/// `<link>`s inside a template are only known once the template is parsed;
/// the transform reports the ones it was not given in
/// [`TransformResult::missing_link_urls`].
pub fn extract_component_resource_urls(
    allocator: &Allocator,
    path: &str,
    source: &str,
    options: Option<&TransformOptions>,
) -> ComponentResourceUrls {
    extract_component_resources(allocator, path, source, options, false)
}

/// [`extract_component_resource_urls`], and with `with_styles` also the inline
/// styles.
///
/// That is for a build tool that expects to change them: it can process them
/// before the first compile and pass them as
/// [`TransformOptions::processed_styles`].
pub fn extract_component_resources(
    allocator: &Allocator,
    path: &str,
    source: &str,
    options: Option<&TransformOptions>,
    with_styles: bool,
) -> ComponentResourceUrls {
    let default_options = TransformOptions::default();
    let options = options.unwrap_or(&default_options);
    if !source_fits(source) {
        return ComponentResourceUrls::default();
    }

    let source_type = SourceType::from_path(path).unwrap_or_default();
    let parser_ret = Parser::new(allocator, source, source_type).parse();
    let program = &parser_ret.program;

    let string_consts = collect_string_consts(allocator, program);
    let classes = crate::util::declared_classes(program);

    #[cfg(feature = "cross_file_elision")]
    if options.resolve_imported_values && project_file(path, options).is_some() {
        // Most URLs are literals. The tsconfig is only looked up for one that is not.
        let asked = std::rc::Rc::<AskedForImports>::default();
        let string_consts = string_consts.with_resolver(asked.clone());
        let urls = resource_urls_of(allocator, &classes, &string_consts, with_styles);
        if !asked.0.get() {
            return urls;
        }
        let analyzer = new_cross_file_analyzer(path, options);
        let string_consts = with_imported_values(string_consts, analyzer.as_ref(), path, options);
        let mut urls = resource_urls_of(allocator, &classes, &string_consts, with_styles);
        if let Some(analyzer) = &analyzer {
            urls.value_dependencies.extend(analyzer.take_value_dependencies());
        }
        return urls;
    }
    resource_urls_of(allocator, &classes, &string_consts, with_styles)
}

/// The resources that `classes` name, nested classes included: the transform
/// compiles those too.
fn resource_urls_of<'a>(
    allocator: &'a Allocator,
    classes: &[crate::util::DeclaredClass<'a, 'a>],
    string_consts: &crate::directive::StringConsts<'a>,
    with_styles: bool,
) -> ComponentResourceUrls {
    let mut urls = ComponentResourceUrls::default();
    for declared in classes {
        let Some((template_url, style_urls)) = super::decorator::extract_component_resource_urls_of(
            allocator,
            declared.class,
            string_consts,
            with_styles.then_some(&mut urls.inline_styles),
        ) else {
            continue;
        };
        if let Some(template_url) = template_url {
            urls.template_urls.push(template_url.to_string());
        }
        urls.style_urls.extend(style_urls.iter().map(ToString::to_string));
    }
    urls
}

/// Inputs of [`compile_component_hmr_update`] besides the file and options.
#[derive(Debug, Default)]
pub struct ComponentHmrUpdateInput<'s> {
    /// The class to compile the update for.
    pub class_name: &'s str,
    /// The `hmr_fingerprint` of the source the running component was compiled
    /// from (see [`TransformResult::hmr_fingerprint`]). When given and this
    /// source has another fingerprint, it differs outside the templates and
    /// styles, so styles that come out empty are not trusted to clear the live
    /// ones.
    pub source_fingerprint: Option<&'s str>,
    /// The class names that fingerprint was taken for (the file's compiled
    /// components). Defaults to `class_name` alone.
    pub compiled_class_names: Option<&'s [&'s str]>,
}

/// An HMR update for one component, from [`compile_component_hmr_update`].
#[derive(Debug, Default)]
pub struct ComponentHmrUpdate {
    /// The update module (see [`crate::generate_hmr_update_module`]). `None`
    /// when there is nothing to send: the class is not a compiled
    /// `@Component`, its `templateUrl` is empty or missing from the resources,
    /// compiling it failed (see `diagnostics`), or the Angular version can't
    /// update it (see [`crate::HmrForm::of_component`]).
    pub module: Option<String>,

    /// The component ID (`path@ClassName`).
    pub component_id: String,

    /// The template function the module installs, as emitted in the ɵcmp.
    pub template_js: String,

    /// The styles the module installs, as emitted in the ɵcmp. `None` when
    /// they are not known (a stylesheet missing from the resources with
    /// nothing else to send, `styles` the evaluator could not read, or a
    /// source that differs from `source_fingerprint`); the module then keeps
    /// the live ones.
    pub styles: Option<Vec<String>>,

    /// The class's `templateUrl`, as written.
    pub template_url: Option<String>,

    /// The class's `styleUrl` / `styleUrls` entries, as written.
    pub style_urls: Vec<String>,

    /// The `href` of each stylesheet `<link>` in the template, as written.
    pub template_style_urls: Vec<String>,

    /// The `templateUrl` when it was not in the resources. Nothing is compiled
    /// then; read it and call again.
    pub missing_template_url: Option<String>,

    /// `styleUrls` and template `<link>` hrefs that were not in the resources.
    /// Read the ones that can be read and call again.
    pub missing_style_urls: Vec<String>,

    /// Inline styles `options.processed_styles` does not have, as
    /// [`TransformResult::unprocessed_styles`].
    pub unprocessed_styles: Vec<InlineStyle>,

    /// The HMR fingerprint of `source` for `compiled_class_names`, as
    /// [`super::component_hmr_fingerprint`] computes it. `None` when the
    /// source did not parse.
    pub fingerprint: Option<String>,

    /// The [`HmrComponent::fingerprint`] of the class. `None` when the class is
    /// not one of `compiled_class_names`, too.
    pub component_fingerprint: Option<String>,

    /// Errors (and other diagnostics) of the parse and the compile.
    pub diagnostics: Vec<OxcDiagnostic>,
}

/// Compile the HMR update module of one component with the options of the
/// full transform.
///
/// Takes the same `options` and `resolved_resources` as
/// [`transform_angular_file`] and does what it does for the class, from one
/// parse of `source`: the same metadata extraction (same-file constants and,
/// with `resolve_imported_values`, imported ones), the same template and style
/// resolution, and the same template compile (`preserveWhitespaces`, i18n
/// message ids, Angular version, debug locations for `path`, template
/// stylesheet links). The update's `template`, `consts`, `decls`, `vars`,
/// `ngContentSelectors` and `styles` are those of the ɵcmp the transform
/// emits, with two exceptions:
///
/// - constants are numbered from `_c0`, as for the first component of a file
///   (the update module declares its own);
/// - `@angular/core` is `i0` (the module binds it) and a `@defer` block whose
///   class lists `deferredImports` gets no dependency function, since the
///   dynamic imports would resolve against the module's own URL.
///
/// HMR always compiles the full (AOT) output without a source map; `jit`,
/// partial `compilation_mode` and `sourcemap` are ignored.
pub fn compile_component_hmr_update(
    allocator: &Allocator,
    path: &str,
    source: &str,
    input: &ComponentHmrUpdateInput<'_>,
    options: Option<&TransformOptions>,
    resolved_resources: Option<&ResolvedResources>,
) -> ComponentHmrUpdate {
    let default_options = TransformOptions::default();
    let options = options.unwrap_or(&default_options);
    let options_full;
    let full = options.compilation_mode == crate::CompilationMode::Full;
    let options = if !options.hmr || options.jit || !full || options.sourcemap {
        options_full = TransformOptions {
            hmr: true,
            jit: false,
            compilation_mode: crate::CompilationMode::Full,
            // The module has no map.
            sourcemap: false,
            ..options.clone()
        };
        &options_full
    } else {
        options
    };
    let empty_resources = ResolvedResources::default();
    let resources = resolved_resources.unwrap_or(&empty_resources);
    let mut update = ComponentHmrUpdate {
        component_id: hmr_component_id(path, input.class_name, options),
        ..ComponentHmrUpdate::default()
    };
    let mut compile = HmrUpdateCompile {
        class_name: input.class_name,
        source_fingerprint: input.source_fingerprint,
        compiled_class_names: input
            .compiled_class_names
            .unwrap_or(std::slice::from_ref(&input.class_name)),
        same_source: true,
        result: &mut update,
    };
    let file = transform_angular_file_aot(
        allocator,
        path,
        source,
        options,
        Some(resources),
        Some(&mut compile),
        std::rc::Rc::default(),
    );
    update.unprocessed_styles = file.unprocessed_styles;
    update.diagnostics = file.diagnostics;
    add_guide_links(&mut update.diagnostics, options.angular_version);
    update
}

/// The class an HMR update is for, in the compile of its file.
struct HmrUpdateCompile<'u> {
    class_name: &'u str,
    source_fingerprint: Option<&'u str>,
    compiled_class_names: &'u [&'u str],
    /// Whether the running component comes from this source, but for its template and styles.
    same_source: bool,
    result: &'u mut ComponentHmrUpdate,
}

impl HmrUpdateCompile<'_> {
    /// Writes the update module of the class once it compiled.
    fn finish<'a>(
        &mut self,
        metadata: &ComponentMetadata<'a>,
        compiled: FullCompilationResult<'a>,
        class_metadata: Option<(&OutputExpression<'a>, &str)>,
        namespaces: &NamespaceRegistry<'a>,
        top_level_names: &rustc_hash::FxHashSet<&str>,
        form: HmrForm,
    ) {
        let update = &mut *self.result;
        update.template_style_urls = compiled.template_style_urls;
        update.missing_style_urls.extend(compiled.missing_link_urls);
        // `compile_component_full` returns Err for anything that breaks the
        // output, so what is left does not stop the update.
        let (Some(parts), Some(reads)) = (compiled.hmr_update, compiled.hmr_reads) else { return };

        // A stylesheet that could not be read is not proof the component has no
        // styles, and neither is an empty answer from a source the running
        // component was not compiled from: only a complete answer may clear the
        // live styles. Content that was read is sent either way.
        let complete = update.missing_style_urls.is_empty() && self.same_source;
        update.styles = (metadata.styles_resolved && (complete || !parts.styles.is_empty()))
            .then_some(parts.styles);

        // Only the component compiled from the same source passes what this one reads. Any passes
        // `@angular/core` first.
        let mut parameters = hmr_parameters(
            metadata,
            reads,
            class_metadata.map(|(e, _)| e),
            namespaces,
            top_level_names,
        );
        if !self.same_source {
            parameters.namespaces.truncate(1);
            parameters.locals.clear();
        }
        let function = crate::hmr::HmrUpdateFunction {
            component_id: &update.component_id,
            class_name: self.class_name,
            namespaces: parameters.namespaces.iter().map(|n| n.assigned_name.as_str()).collect(),
            locals: parameters.locals.iter().map(oxc_str::Ident::as_str).collect(),
            form,
        };
        update.module = Some(if complete && metadata.styles_resolved {
            function.with_definitions(
                &compiled.declarations_js.code,
                &compiled.fac_js.code,
                &compiled.cmp_js.code,
                class_metadata
                    .map(|(_, js)| js)
                    .into_iter()
                    .chain(compiled.class_debug_info_js.as_ref().map(|js| js.code.as_str())),
            )
        } else {
            function.with_live_definition(
                Some(parts.declarations_js.as_str()).filter(|js| !js.is_empty()),
                Some(crate::hmr::HmrTemplateFields {
                    template_js: &parts.template_js,
                    decls: parts.decls,
                    vars: parts.vars,
                    consts_js: parts.consts_js.as_deref(),
                    ng_content_selectors_js: parts.ng_content_selectors_js.as_deref(),
                    animations_feature: parts.animations_feature,
                }),
                update.styles.as_deref(),
                metadata.encapsulation == super::metadata::ViewEncapsulation::Emulated,
            )
        });
        update.template_js = parts.template_js;
    }
}

/// The id that the HMR code of a component and the development server know it by: its class, and
/// its file relative to the root directories (`extractHmrMetatadata` in ngtsc).
fn hmr_component_id(path: &str, class_name: &str, options: &TransformOptions) -> String {
    use super::source_locations::{project_relative_path, to_file_name_lower_case};
    let Some(roots) = &options.root_dirs else { return format!("{path}@{class_name}") };
    let case_sensitive = options.use_case_sensitive_file_names;
    let file = project_relative_path(path, roots, case_sensitive)
        .filter(|file| !file.is_empty())
        .unwrap_or_else(|| {
            if case_sensitive { path.to_string() } else { to_file_name_lower_case(path) }
        });
    format!("{file}@{class_name}")
}

/// What the update function of a component is passed: the modules and the names of the file that
/// `reads`, those of its definitions, and its `ɵsetClassMetadata` name.
fn hmr_parameters<'a>(
    metadata: &ComponentMetadata<'a>,
    mut reads: HmrReads<'a>,
    class_metadata: Option<&OutputExpression<'a>>,
    namespaces: &NamespaceRegistry<'a>,
    top_level_names: &rustc_hash::FxHashSet<&str>,
) -> HmrFunctionParameters<'a> {
    if let Some(class_metadata) = class_metadata {
        reads.visit_expression(class_metadata);
    }
    // What the functions of the `@defer` blocks can read. ngtsc takes what they do read, which
    // the next template may change.
    let by_block = metadata.deferred_imports_by_block.iter().flat_map(|(_, classes)| classes);
    for class in by_block.chain(&metadata.deferred_import_list).chain(&metadata.deferred_imports) {
        let import = metadata.deferred_import_refs.iter().find(|import| import.key == *class);
        reads.add(import.and_then(|import| import.namespace).unwrap_or(*class));
    }
    reads.dependencies(
        metadata.class_name.as_str(),
        |alias| namespaces.module_of(alias),
        top_level_names,
    )
}

/// The code that listens for the updates of a component (`compileHmrInitializer` in ngtsc).
fn hmr_initializer<'a>(
    allocator: &'a Allocator,
    metadata: &ComponentMetadata<'a>,
    component_id: &str,
    parameters: HmrFunctionParameters<'a>,
    form: HmrForm,
) -> OutputExpression<'a> {
    let read = |name| {
        OutputExpression::ReadVar(oxc_allocator::Box::new_in(
            ReadVarExpr { name, source_span: None },
            &allocator,
        ))
    };
    let class_name = metadata.class_name;
    let file = component_id.rsplit_once('@').map_or(component_id, |(file, _)| file);
    let mut meta =
        crate::hmr::HmrMetadata::new(read(class_name), class_name, Ident::from_in(file, allocator));
    meta.form = form;
    meta.namespace_dependencies = parameters.namespaces;
    for name in parameters.locals {
        meta.add_local_dependency(name, read(name));
    }
    crate::hmr::compile_hmr_initializer(allocator, &meta)
}

/// `ɵsetClassMetadata` of a component, when `options` ask for it.
#[expect(clippy::too_many_arguments)]
fn component_class_metadata<'a>(
    allocator: &'a Allocator,
    class: &'a oxc_ast::ast::Class<'a>,
    source: &'a str,
    template: &'a str,
    metadata: &ComponentMetadata<'a>,
    has_defer_block: bool,
    options: &TransformOptions,
    string_consts: &crate::directive::StringConsts<'a>,
    import_map: &ImportMap<'a>,
    namespaces: &mut NamespaceRegistry<'a>,
) -> Option<OutputExpression<'a>> {
    use crate::output::ast::{OutputExpression, ReadVarExpr};

    if !options.emit_class_metadata || options.advanced_optimizations {
        return None;
    }
    // ALL of the class's `@angular/core` decorators, in source order: ngtsc's
    // `extractClassMetadata` filters on `isAngularDecorator`, so a second
    // `@Component` (kept on the emitted class like ngtsc's `__decorate` entry)
    // or a co-located `@Injectable` appears alongside the decorator that was
    // compiled (issue #521).
    let angular_decorators: std::vec::Vec<_> = class
        .decorators
        .iter()
        .filter(|d| crate::directive::is_angular_core_decorator(d, Some(string_consts)))
        .collect();
    if angular_decorators.is_empty() {
        return None;
    }
    // Constructor deps and the namespace registry give imported types their
    // namespace (`i1.SomeService` instead of `SomeService`).
    let mut class_metadata = R3ClassMetadata {
        r#type: OutputExpression::ReadVar(oxc_allocator::Box::new_in(
            ReadVarExpr { name: metadata.class_name, source_span: None },
            &allocator,
        )),
        decorators: build_decorator_metadata_array(
            allocator,
            &angular_decorators,
            Some(source),
            Some(template),
            Some(metadata.styles.as_slice()),
            find_component_decorator(&class.decorators, string_consts),
            Some(string_consts),
        ),
        ctor_parameters: build_ctor_params_metadata_in(
            allocator,
            class,
            metadata.constructor_deps.as_ref().map(|v| v.as_slice()),
            namespaces,
            import_map,
            Some(source),
            Some(string_consts),
        ),
        prop_decorators: build_prop_decorators_metadata_in(
            allocator,
            class,
            Some(source),
            namespaces,
            Some(string_consts),
        ),
    };
    if options.lazy_class_references && !options.compilation_mode.is_partial() {
        class_metadata.read_args_later();
    }
    // With `deferredImports` and a `@defer` that loads them, the metadata
    // comes from `ɵsetClassMetadataAsync`: its callback gets the loaded classes
    // as parameters, so nothing else names the imports and bundlers drop them.
    // Without `@defer`, or under HMR, the classes are imported as usual.
    let deferred_deps = if has_defer_block && !options.hmr {
        super::defer_resolver::build_defer_per_component_deps(
            allocator,
            &metadata.deferred_imports,
            import_map,
        )
    } else {
        oxc_allocator::Vec::new_in(&allocator)
    };
    let core_namespace = namespaces.angular_core_ns().as_str();
    Some(match options.compilation_mode {
        // Like `compileComponentDeclareClassMetadata` (class_metadata.ts:50):
        // sync `ɵɵngDeclareClassMetadata` without deferred deps, else
        // `ɵɵngDeclareClassMetadataAsync`.
        crate::CompilationMode::Partial => {
            crate::partial::compile_component_declare_class_metadata(
                allocator,
                core_namespace,
                allocator.alloc_str(&crate::partial::declaration_version(options.angular_version)),
                &class_metadata,
                deferred_deps.as_slice(),
            )
        }
        crate::CompilationMode::Full if deferred_deps.is_empty() => {
            compile_class_metadata(allocator, core_namespace, &class_metadata)
        }
        crate::CompilationMode::Full => compile_component_class_metadata(
            allocator,
            core_namespace,
            &class_metadata,
            Some(deferred_deps.as_slice()),
        ),
    })
}

/// Compile a component template and generate ɵcmp/ɵfac definitions.
///
/// The `pool_starting_index` parameter is used to ensure constant names don't conflict
/// when compiling multiple components in the same file. Each component continues from
/// where the previous component's pool left off.
///
/// The `namespace_registry` parameter is used to track and assign namespace aliases
/// for imported modules. It is shared across all components in the file to ensure
/// consistent namespace assignments for factory generation and import statements.
/// Partial-mode component compile: bypass the entire template/IR pipeline
/// and emit `ɵɵngDeclareComponent` + `ɵɵngDeclareFactory` directly from the
/// metadata. The linker re-parses the verbatim template at consumer build
/// time. See `crate::partial::component` for the shape.
fn compile_component_partial<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    template: &'a str,
    template_source: Option<&'a str>,
    template_has_blocks: bool,
    metadata: &ComponentMetadata<'a>,
    view_queries: &[R3QueryMetadata<'a>],
    content_queries: &[R3QueryMetadata<'a>],
    defer_block_dependencies: &[Option<OutputExpression<'a>>],
    dependencies: &[TemplateDependency<'a>],
    angular_version: Option<AngularVersion>,
    pool_starting_index: u32,
    namespace_registry: &mut NamespaceRegistry<'a>,
    emitter: &JsEmitter,
    template_positions: TemplatePositions,
) -> FullCompilationResult<'a> {
    let version = allocator.alloc_str(&crate::partial::declaration_version(angular_version));
    // ngtsc emits `ɵfac` before `ɵcmp`, so the factory's dependencies take
    // their namespace aliases before the host directives do.
    let fac_expr = crate::partial::component::compile_declare_factory_for_component(
        allocator,
        core_namespace,
        version,
        metadata,
        namespace_registry,
    );
    let host_directive_refs: Vec<OutputExpression<'a>> = metadata
        .host_directives
        .iter()
        .map(|hd| crate::component::create_directive_reference(allocator, hd, namespace_registry))
        .collect();
    let inputs = crate::partial::PartialComponentInputs {
        template,
        template_source,
        template_span: if metadata.template.is_none() {
            Some(Span::sized(0, template.len() as u32))
        } else {
            metadata.template_span.map(|text| file_span(Span::new(text.start - 1, text.end + 1)))
        },
        template_has_blocks,
        has_eager_change_detection: angular_version
            .is_none_or(|version| version.has_eager_change_detection()),
        is_inline: metadata.template.is_some(),
        content_queries,
        view_queries,
        defer_block_dependencies,
        dependencies,
        host_directive_refs: &host_directive_refs,
    };
    let cmp_expr = crate::partial::compile_declare_component_from_metadata(
        allocator,
        core_namespace,
        version,
        metadata,
        &inputs,
    );

    // Detect `@defer` block presence by a cheap string scan — partial
    // mode skips the template pipeline, but the caller's class-metadata
    // dispatch uses this flag to decide whether to build deferred-deps
    // and pick `ɵɵngDeclareClassMetadataAsync` over the sync form. A
    // false positive (e.g. `@defer` inside a string literal in the
    // template) is harmless: `deferred_deps` will be built from
    // `metadata.deferred_imports`, which is empty when the user hasn't
    // declared deferrable imports, and the dispatch falls back to sync.
    // A false NEGATIVE silently strips the async lazy-loading metadata —
    // so err on the side of detection.
    let has_defer_block = template.contains("@defer");

    let mut cmp_js = emitter.emit_expression_code(&cmp_expr);
    let mut fac_js = emitter.emit_expression_code(&fac_expr);
    for code in [&mut cmp_js, &mut fac_js] {
        code.resolve_positions(|offset| template_positions.get(offset));
    }
    FullCompilationResult {
        warnings: Vec::new(),
        resolves_at_runtime: false,
        template_js: None,
        cmp_js,
        fac_js,
        declarations_js: EmittedCode::default(),
        template_positions,
        hmr_reads: None,
        class_debug_info_js: None,
        next_pool_index: pool_starting_index,
        ng_content_selectors: Vec::new(),
        has_defer_block,
        implicitly_deferred_imports: Vec::new(),
        explicitly_deferred_imports: Vec::new(),
        // Set by the caller, which has read the template.
        template_style_urls: Vec::new(),
        missing_link_urls: Vec::new(),
        unprocessed_styles: Vec::new(),
        hmr_update: None,
        cmp_definition: None,
        inherited_fixups: Vec::new(),
    }
}

/// Where a template's text lives, so a parse error in it can be reported with a position.
enum TemplateOrigin<'s> {
    /// The text is `source.text()[offset..]`, and `source` is the text the diagnostics
    /// are rendered against.
    InSource {
        path: &'s str,
        source: &'s LineIndex<'s>,
        offset: u32,
        /// For a template written with escapes or with CR line breaks, the source
        /// offset of each template byte, then the end of the literal: an escape maps
        /// to its backslash, as in Angular's `EscapedCharacterCursor`. `None` when
        /// the template is the source text as written.
        raw_offsets: Option<Vec<u32>>,
    },
    /// The text is a separate file, named as the component in the file `path` wrote its
    /// `templateUrl`.
    External { url: &'s str, path: &'s str },
    /// The text cannot be located in a file.
    Unknown,
}

impl<'s> TemplateOrigin<'s> {
    /// The origin of a component's template: its `templateUrl` file, or its inline
    /// template when it is one string or template literal of the source (escapes and
    /// CR line breaks included). An inline template built from several strings, or
    /// with an escape `cook_literal` does not map, has no exact position.
    fn of_component(
        metadata: &'s ComponentMetadata<'_>,
        template: &str,
        path: &'s str,
        source: &'s LineIndex<'s>,
        resolved_resources: Option<&ResolvedResources>,
    ) -> Self {
        // With `templateUrl` set and resolved resources present, the resolved
        // template is the external file even when the inline `template` happens
        // to hold identical text (`resolve_template` prefers the URL, matching
        // upstream `parseTemplateDeclaration`'s isInline:false). With no
        // resources, `resolve_template` skipped the URL and `template` is
        // whatever inline text existed — fall through to the InSource checks.
        if let Some(url) = &metadata.template_url
            && resolved_resources.is_some()
        {
            return Self::External { url: url.as_str(), path };
        }
        if metadata.template.as_ref().is_none_or(|inline| inline.as_str() != template) {
            return Self::Unknown;
        }
        metadata
            .template_span
            .map_or(Self::Unknown, |span| Self::of_literal(template, path, source, span))
    }

    /// The origin of a `template` that is the string or template literal of `source` whose text,
    /// without its quotes, is at `span`.
    fn of_literal(template: &str, path: &'s str, source: &'s LineIndex<'s>, span: Span) -> Self {
        let Some(raw) = source.text().get(span.start as usize..span.end as usize) else {
            return Self::Unknown;
        };
        let raw_offsets = if raw == template {
            None
        } else {
            // As `template_source` maps the template for `ɵɵattachSourceLocations`.
            let is_template_literal = span
                .start
                .checked_sub(1)
                .is_some_and(|quote| source.text().as_bytes().get(quote as usize) == Some(&b'`'));
            match super::source_locations::cook_literal(raw, span.start, is_template_literal) {
                Some((cooked, mut offsets)) if cooked == template => {
                    offsets.push(span.end);
                    Some(offsets)
                }
                _ => return Self::Unknown,
            }
        };
        Self::InSource { path, source, offset: span.start, raw_offsets }
    }
}

/// Where the text of a template is among the positions of the source map (see
/// [`Mark`](crate::output::source_map::Mark)).
enum TemplatePositions {
    /// All of it, from this position on.
    From(u32),
    /// The position of each byte, then of the end.
    Each(Vec<u32>),
    /// It is not the text of a file. ngtsc maps no code of a template that is not one string or
    /// template literal, as it may come from several files.
    Unknown,
}

impl TemplatePositions {
    /// The positions of a component's template, whose file is added to `map_files` if it has one.
    fn of_component(
        metadata: &ComponentMetadata<'_>,
        template: &str,
        path: &str,
        source: &LineIndex<'_>,
        root_dirs: Option<&[String]>,
        resolved_resources: Option<&ResolvedResources>,
        map_files: &mut MapFiles,
    ) -> Self {
        match TemplateOrigin::of_component(metadata, template, path, source, resolved_resources) {
            TemplateOrigin::External { url, path } => {
                let name = super::source_locations::resource_path(path, url, root_dirs);
                map_files
                    .add(source.text().len(), &name, template)
                    .map_or(Self::Unknown, Self::From)
            }
            origin => Self::of_literal(origin),
        }
    }

    /// The positions of a template that is a literal of the file, if `origin` says so.
    fn of_literal(origin: TemplateOrigin<'_>) -> Self {
        match origin {
            TemplateOrigin::InSource { raw_offsets: Some(offsets), .. } => Self::Each(offsets),
            TemplateOrigin::InSource { offset, .. } => Self::From(offset),
            TemplateOrigin::External { .. } | TemplateOrigin::Unknown => Self::Unknown,
        }
    }

    /// The position of a byte offset in the template.
    fn get(&self, offset: u32) -> Option<u32> {
        match self {
            Self::From(start) => Some(start + offset),
            Self::Each(positions) => positions.get(offset as usize).or(positions.last()).copied(),
            Self::Unknown => None,
        }
    }
}

/// The literal of an inline template as the source has it, when its escapes or CR line breaks
/// make it differ from the template.
fn raw_template_literal<'a>(
    allocator: &'a Allocator,
    metadata: &ComponentMetadata<'_>,
    template: &str,
    source: &str,
    resolved_resources: Option<&ResolvedResources>,
) -> Option<RawLiteral<'a>> {
    // Cases without a position in the source, as in `TemplateOrigin::of_component`.
    if metadata.template_url.is_some() && resolved_resources.is_some()
        || metadata.template.as_ref().is_none_or(|inline| inline.as_str() != template)
    {
        return None;
    }
    let span = metadata.template_span?;
    let raw = source.get(span.start as usize..span.end as usize)?;
    (raw != template).then(|| RawLiteral {
        text: allocator.alloc_str(raw),
        is_template_literal: source[..span.start as usize].ends_with('`'),
    })
}

/// Converts template errors (from the HTML parser or the HTML-to-R3 transform) to
/// diagnostics that say where they are: as a label when the template is part of the
/// rendered source, and as `file:line:column` (or a line and column within the
/// template) in the help text. An error without a position keeps only its message.
fn html_parse_error_diagnostics<'t>(
    errors: &'t [crate::util::ParseError],
    origin: &'t TemplateOrigin<'t>,
) -> impl Iterator<Item = OxcDiagnostic> + 't {
    let mut locator = TemplateLocator::new(origin);
    errors.iter().map(move |error| {
        // A message quoting template text with a lone surrogate (`\uD83D`) shows it
        // as U+FFFD, as ngc's message reads once it is written out as UTF-8.
        let diagnostic = ng_error(
            ErrorCode::TemplateParseError,
            crate::util::lone_surrogate::lossy(&error.msg).into_owned(),
        );
        // An error with an empty default span has no position. The transform places
        // expression parser errors where Angular reports them, so this is a fallback.
        if error.span.start.file.content.is_empty() {
            return diagnostic;
        }
        let span = Span::new(error.span.start.offset, error.span.end.offset);
        locator.locate(diagnostic, &error.span.start.file.content, span)
    })
}

/// The errors Angular throws when it emits a template, located at their label, which is a span
/// in `template`, as [`html_parse_error_diagnostic`] does.
fn emit_error_diagnostics<'t>(
    errors: Vec<OxcDiagnostic>,
    template: &'t str,
    origin: &'t TemplateOrigin<'t>,
) -> impl Iterator<Item = OxcDiagnostic> + 't {
    let mut locator = TemplateLocator::new(origin);
    errors.into_iter().map(move |error| {
        let Some(label) = error.labels.first() else { return error };
        let start = label.offset();
        let span = Span::new(start, start + label.len());
        locator.locate(OxcDiagnostic::error(error.message.clone()), template, span)
    })
}

/// Angular's `analyzeForeignComponentFeatures`, for a component without foreign components: no
/// `@content` block has a valid parent.
fn misplaced_content_block_diagnostics(
    nodes: &[R3Node<'_>],
    template: &str,
    origin: &TemplateOrigin<'_>,
    diagnostics: &mut Vec<OxcDiagnostic>,
) {
    struct Finder(Vec<Span>);
    impl<'a> R3Visitor<'a> for Finder {
        fn visit_content_block(&mut self, block: &R3ContentBlock<'a>) {
            self.0.push(block.source_span);
            visit_all(self, &block.children);
        }
    }
    let mut finder = Finder(Vec::new());
    visit_all(&mut finder, nodes);
    let mut locator = TemplateLocator::new(origin);
    diagnostics.extend(finder.0.into_iter().map(|span| {
        let diagnostic = ng_error(
            ErrorCode::InvalidContentPlacement,
            "@content blocks are only valid as direct children of foreign components.",
        );
        locator.locate(diagnostic, template, span)
    }));
}

/// Places diagnostics in a template.
struct TemplateLocator<'t> {
    origin: &'t TemplateOrigin<'t>,
    /// The lines of the template the last position was in, when it has no place in a source.
    lines: Option<LineIndex<'t>>,
}

impl<'t> TemplateLocator<'t> {
    fn new(origin: &'t TemplateOrigin<'t>) -> Self {
        Self { origin, lines: None }
    }

    /// `diagnostic` at `span`, a span in `template`.
    fn locate(
        &mut self,
        diagnostic: OxcDiagnostic,
        template: &'t str,
        span: Span,
    ) -> OxcDiagnostic {
        let Span { start, end, .. } = span;
        match self.origin {
            TemplateOrigin::InSource { path, source, offset, raw_offsets } => {
                // A template offset past the end maps to the end of the literal.
                let map = |at: u32| match raw_offsets {
                    Some(raw) => raw.get(at as usize).or(raw.last()).copied().unwrap_or(*offset),
                    None => offset + at,
                };
                let (start, mut end) = (map(start), map(end.max(start)));
                // ngc's `getTemplateDiagnostics` widens an empty span by one, so the
                // label covers the character at the error (the closing quote at the end).
                if end <= start {
                    let width = source
                        .text()
                        .get(start as usize..)
                        .and_then(|rest| rest.chars().next())
                        .map_or(0, char::len_utf8);
                    end = start + u32::try_from(width).unwrap_or(0);
                }
                let (line, column) = source.line_and_column(start);
                end_parser_error(diagnostic, path, line, column)
                    .with_label(Span::new(start, end))
                    .with_help(format!("{path}:{line}:{column}"))
            }
            TemplateOrigin::External { url, path } => {
                let (line, column) = self.line_and_column(template, start);
                let file = super::source_locations::resource_path(path, url, None);
                end_parser_error(diagnostic, &file, line, column)
                    .with_help(format!("{url}:{line}:{column}"))
            }
            TemplateOrigin::Unknown => {
                let (line, column) = self.line_and_column(template, start);
                end_parser_error(diagnostic, "", line, column)
                    .with_help(format!("line {line}, column {column} of the template"))
            }
        }
    }

    fn line_and_column(&mut self, template: &'t str, offset: u32) -> (usize, usize) {
        if !self.lines.as_ref().is_some_and(|lines| std::ptr::eq(lines.text(), template)) {
            self.lines = None;
        }
        self.lines.get_or_insert_with(|| LineIndex::of_text(template)).line_and_column(offset)
    }
}

/// `diagnostic` with [`with_parser_position`], where a template's lines and columns count from 0.
fn end_parser_error(
    mut diagnostic: OxcDiagnostic,
    file: &str,
    line: usize,
    column: usize,
) -> OxcDiagnostic {
    if diagnostic.message.starts_with(PARSER_ERROR) {
        diagnostic.message =
            with_parser_position(&diagnostic.message, file, line - 1, column - 1).into();
    }
    diagnostic
}

/// The standalone component or directive a class an `imports` entry names
/// refers to (see [`ImportedClass`]).
type ImportSelector<'f> = &'f dyn Fn(&ImportRef<'_>) -> Option<ImportedClass>;

/// [`ComponentScopes`] of `file`.
#[cfg(feature = "cross_file_elision")]
struct FileScopes<'f, 'a> {
    analyzer: &'f CrossFileAnalyzer,
    file: CompiledFile<'f, 'a>,
}

#[cfg(feature = "cross_file_elision")]
impl ComponentScopes for FileScopes<'_, '_> {
    fn scope(&self, component: ScopedComponent<'_, '_>) -> Option<ComponentScope> {
        self.analyzer.component_scope(self.file, component)
    }

    fn class_use(&self, class: &ScopeClass, position: u32) -> ScopeClassUse {
        self.analyzer.scope_class_use(self.file, class, position)
    }

    fn creates_cycle(&self, class: &ScopeClass) -> bool {
        self.analyzer.creates_cycle(self.file, class)
    }
}

/// What `@defer` reads of the standalone component or directive an `imports`
/// entry refers to.
pub(super) struct ImportedClass {
    pub(super) class_use: super::defer_resolver::ClassUse,
    /// Whether a named import brings it in, which `@defer` may then replace
    /// with a dynamic `import()`.
    pub(super) is_imported: bool,
    /// The file that declares the class (empty for this file) and its name
    /// there: two references to one class are listed once.
    pub(super) declaration: (String, String),
}

/// The module and the name of the export an imported `imports` entry reads:
/// `Cmp` of `import { Cmp }` and `ns.Cmp` of `import * as ns` read the same
/// one from the same module.
pub(super) fn imported_export<'a>(
    import_map: &ImportMap<'a>,
    import: &ImportRef<'a>,
) -> Option<(Ident<'a>, Ident<'a>)> {
    let info = import_map.get(&import.namespace.unwrap_or(import.name))?;
    if info.is_type_only {
        return None;
    }
    match import.namespace {
        Some(_) if !info.is_named_import => Some((info.source_module, import.name)),
        None if info.is_named_import => {
            Some((info.source_module, info.imported_name.unwrap_or(import.name)))
        }
        _ => None,
    }
}

/// The [`ImportedClass`] a class of the file being compiled is.
fn local_class<'p>(
    program: &'p oxc_ast::ast::Program<'p>,
    consts: &crate::directive::StringConsts<'p>,
    import: &ImportRef<'_>,
    implicit_standalone: bool,
) -> Option<ImportedClass> {
    if import.namespace.is_some() {
        return None;
    }
    let class_use = super::defer_resolver::local_standalone_class_selector(
        program,
        consts,
        &import.name,
        implicit_standalone,
    )?;
    Some(ImportedClass {
        class_use,
        is_imported: false,
        declaration: (String::new(), import.name.to_string()),
    })
}

/// ngc's `DeferredSymbolTracker.canDefer` for the import declaration that
/// binds a name, given the `imports` entries the component being compiled
/// marks as deferrable candidates.
type CanDefer<'f> = &'f dyn Fn(&str, &[Ident<'_>]) -> bool;

/// What `@defer` may lazy-load among a component's `imports`, as ngc's
/// `resolveDeferBlocks` finds it.
struct DeferCandidates<'a> {
    /// Each `imports` class with a known selector.
    candidates: std::vec::Vec<super::defer_resolver::Candidate<'a>>,
    /// The candidates the template matches only inside `@defer` blocks.
    block_only: std::vec::Vec<Ident<'a>>,
    /// The `imports` entries naming a `block_only` candidate a named import
    /// brings in, one per entry: the identifiers ngc's
    /// `registerDeferrableCandidate` marks.
    marked: std::vec::Vec<Ident<'a>>,
}

/// The [`DeferCandidates`] of a component, or `None` when its template has
/// no `@defer` block or its `imports` names no class. Only an entry of an
/// `imports` array literal can be marked: one that doesn't name a class (a
/// spread, a nested array, `ns.Cmp`) is never marked, as ngc's
/// `registerDeferrableCandidate` skips anything but an identifier, and the
/// classes it brings in stay eager, like the classes of a `const` array
/// (`imports: IMPORTS`). `candidates` are those that ngc's scope has before
/// `imports`: the classes of `deferredImports`, and `own`, the component itself.
fn implicit_defer_candidates<'a>(
    metadata: &ComponentMetadata<'a>,
    nodes: &[crate::ast::r3::R3Node<'a>],
    mut candidates: std::vec::Vec<super::defer_resolver::Candidate<'a>>,
    own: Option<Ident<'a>>,
    angular_version: Option<AngularVersion>,
    import_selector: ImportSelector<'_>,
) -> Option<DeferCandidates<'a>> {
    if let Some(OutputExpression::LiteralArray(raw_imports)) = &metadata.raw_imports
        && raw_imports.entries.len() != metadata.import_entry_classes.len()
    {
        return None;
    }
    if metadata.import_refs.is_empty() || !super::defer_resolver::template_has_defer_block(nodes) {
        return None;
    }
    let mut imported = std::vec::Vec::new();
    // Each class is listed once, where `imports` first names it, as ngc's
    // scope does; an identifier naming it may still lazy-load it.
    let deferred = candidates.len();
    let mut declarations = std::vec::Vec::new();
    if let Some(own) = own
        && let Some(index) = candidates.iter().position(|(name, _)| *name == own)
    {
        declarations.push(((String::new(), own.to_string()), index));
    }
    for import in &metadata.import_refs {
        let Some(class) = import_selector(import) else { continue };
        if class.is_imported {
            imported.push(import.key);
        }
        if let Some(&(_, index)) =
            declarations.iter().find(|(declaration, _)| *declaration == class.declaration)
        {
            if class.is_imported && !imported.contains(&candidates[index].0) {
                candidates[index].0 = import.key;
            }
        } else {
            declarations.push((class.declaration, candidates.len()));
            candidates
                .push((import.key, super::defer_resolver::CandidateUse::of(&class.class_use)));
        }
    }
    super::defer_resolver::order_candidates(&mut candidates, deferred, angular_version);
    let block_only = super::defer_resolver::implicitly_deferred_imports(nodes, &candidates);
    let marked = metadata
        .import_entry_classes
        .iter()
        .flatten()
        .map(|(name, _)| *name)
        .filter(|name| block_only.contains(name) && imported.contains(name))
        .collect();
    Some(DeferCandidates { candidates, block_only, marked })
}

/// A component as an entry of its own `dependencies`
/// (`componentDependenciesToDeclarations` in ngtsc's component `handler.ts`).
fn own_dependency<'a>(
    allocator: &'a Allocator,
    metadata: &ComponentMetadata<'a>,
) -> super::metadata::TemplateDependency<'a> {
    let mut itself = super::metadata::TemplateDependency::directive(
        allocator,
        metadata.class_name,
        metadata.selector.unwrap_or_else(|| Ident::from("ng-component")),
        true,
    );
    itself.inputs.extend(metadata.inputs.iter().map(|input| input.binding_property_name));
    itself.outputs.extend(metadata.outputs.iter().map(|(_, binding)| *binding));
    itself.export_as.extend(metadata.export_as.iter().copied());
    itself
}

/// The class of this file that `name` in a component's `imports` refers to, as
/// an entry of the component's `dependencies`, with its span. `None` for a
/// class of another file, and for one the compiler leaves to the JIT compiler
/// or doesn't compile.
pub(super) fn local_dependency<'a>(
    name: Ident<'a>,
    import_map: &ImportMap<'a>,
    file: FileInfo<'_, 'a>,
) -> Option<(super::metadata::TemplateDependency<'a>, Span)> {
    use super::metadata::{TemplateDependency, TemplateDependencyKind};
    use crate::directive::{Evaluator, RefKind, Value};
    let FileInfo { allocator, source, consts, implicit_standalone } = file;
    let value = Evaluator::this_file(consts).evaluate_name(name.as_str());
    let Value::Reference { kind: RefKind::Class(class), .. } = value else { return None };
    if find_jit_forced_decorator(class, consts).is_some() {
        return None;
    }
    let source = Some(source);
    let class_name = class.id.as_ref()?.name;
    let dependency = if let Some(metadata) = extract_component_metadata(
        allocator,
        class,
        implicit_standalone,
        import_map,
        source,
        consts,
    ) {
        own_dependency(allocator, &metadata)
    } else if let Some(metadata) =
        extract_directive_metadata(allocator, class, implicit_standalone, source, consts)
    {
        let mut directive = TemplateDependency::directive(allocator, class_name, class_name, false);
        // No template matches one without a selector.
        directive.selector = metadata.selector;
        directive.inputs.extend(metadata.inputs.iter().map(|input| input.binding_property_name));
        directive.outputs.extend(metadata.outputs.iter().map(|(_, binding)| *binding));
        directive.export_as.extend(metadata.export_as.iter().copied());
        directive
    } else if let Some(metadata) =
        extract_pipe_metadata_in(allocator, class, implicit_standalone, source, Some(consts))
    {
        // Without a name, ngtsc has it by that of the class.
        TemplateDependency::pipe(allocator, class_name, metadata.pipe_name.unwrap_or(class_name))
    } else if find_ng_module_decorator(&class.decorators, Some(consts)).is_some() {
        TemplateDependency {
            kind: TemplateDependencyKind::NgModule,
            selector: None,
            ..TemplateDependency::directive(allocator, class_name, class_name, false)
        }
    } else {
        return None;
    };
    Some((dependency, class.span))
}

/// The class names two or more classes of the file declare (in different
/// functions or blocks). A `namespace` member never gets HMR code, so it
/// does not count.
pub(super) fn ambiguous_class_names<'a>(
    declared_classes: &[crate::util::DeclaredClass<'_, 'a>],
) -> rustc_hash::FxHashSet<&'a str> {
    let mut seen = rustc_hash::FxHashSet::default();
    let mut ambiguous = rustc_hash::FxHashSet::default();
    for name in declared_classes
        .iter()
        .filter(|declared| declared.namespace.is_none())
        .filter_map(|declared| declared.class.id.as_ref())
    {
        if !seen.insert(name.name.as_str()) {
            ambiguous.insert(name.name.as_str());
        }
    }
    ambiguous
}

/// The `imports` entries that a component marks as deferrable candidates.
#[cfg(feature = "cross_file_elision")]
#[derive(Default)]
struct DeferrableMarks<'a> {
    /// See [`DeferCandidates::marked`].
    known: std::vec::Vec<Ident<'a>>,
    /// Others that ngtsc may mark: the selector of the class isn't known here, or a field of the
    /// component (see [`crate::directive::StringConsts::is_left_out`]).
    possible: std::vec::Vec<Ident<'a>>,
}

/// The nodes of the template of a component whose code is not made here. `None` when it has errors.
#[cfg(feature = "cross_file_elision")]
fn template_nodes<'a>(
    allocator: &'a Allocator,
    template: &'a str,
    path: &str,
    preserve_whitespaces: Option<bool>,
    interpolation: Option<InterpolationMarkers<'a>>,
    options: &TransformOptions,
) -> Option<OxcVec<'a, R3Node<'a>>> {
    let parse_options = ParseTemplateOptions {
        preserve_whitespaces: preserve_whitespaces
            .or(options.preserve_whitespaces)
            .unwrap_or(false),
        enable_block_syntax: true,
        enable_let_syntax: true,
        tokenize_expansion_forms: true,
        syntax: TemplateSyntax::of(options.angular_version),
        interpolation: interpolation.map(InterpolationMarkers::to_owned),
        ..Default::default()
    };
    let html_result = HtmlParser::with_options(allocator, template, path, &parse_options).parse();
    if !html_result.errors.is_empty() {
        return None;
    }
    let untrimmed: &'a [crate::ast::html::HtmlNode<'a>] = allocator.alloc(html_result.nodes);
    let nodes = if parse_options.preserve_whitespaces {
        untrimmed
    } else {
        allocator.alloc(remove_whitespaces(allocator, untrimmed, true)) as &_
    };
    let r3_transform_options = R3TransformOptions {
        collect_comment_nodes: parse_options.collect_comment_nodes,
        angular_version: options.angular_version,
        enable_i18n_legacy_message_id_format: options.enable_i18n_legacy_message_id_format,
        i18n_trims_message_ids: !options.i18n_preserve_whitespace_for_legacy_extraction,
        i18n_message_spans: options.sourcemap,
    };
    let result = HtmlToR3Transform::new(allocator, template, r3_transform_options)
        .with_interpolation(interpolation)
        .with_untrimmed_nodes(untrimmed)
        .transform(nodes);
    result.errors.is_empty().then_some(result.nodes)
}

/// The [`DeferrableMarks`] of another component of the file; none for any other class, or when
/// only `deferredImports` can be deferred. Its template is parsed, as `compile_component_full`
/// does, only when it may hold a `@defer` block. One that fails to parse fails to compile too.
#[cfg(feature = "cross_file_elision")]
#[expect(clippy::too_many_arguments)]
fn component_deferrable_marks<'a>(
    allocator: &'a Allocator,
    class: &'a oxc_ast::ast::Class<'a>,
    path: &str,
    source: &'a str,
    options: &TransformOptions,
    import_map: &ImportMap<'a>,
    string_consts: &crate::directive::StringConsts<'a>,
    resolved_resources: Option<&ResolvedResources>,
    import_selector: ImportSelector<'_>,
) -> DeferrableMarks<'a> {
    if options.only_explicit_defer_dependency_imports
        || find_jit_forced_decorator(class, string_consts).is_some()
    {
        return DeferrableMarks::default();
    }
    let Some(metadata) = extract_component_metadata(
        allocator,
        class,
        options.implicit_standalone(),
        import_map,
        Some(source),
        string_consts,
    ) else {
        return DeferrableMarks::default();
    };
    let fields = ["template", "templateUrl", "imports", "standalone", "deferredImports"];
    let has_unread_field = super::decorator::leaves_out(class, &fields, string_consts);
    let mut marks = DeferrableMarks::default();
    let entries = metadata.import_entry_classes.iter().flatten().map(|(name, _)| *name);
    if has_unread_field {
        marks.possible.extend(entries.clone());
    }
    let (Some(template), _) = resolve_template(&metadata, resolved_resources) else {
        return marks;
    };
    // With block names, no `imports` entry is deferred (`resolve_implicit_defer`
    // is skipped): each stays a static reference.
    if metadata.import_entry_classes.is_empty()
        || !template.contains("@defer")
        || metadata.deferred_imports_form == Some(super::metadata::DeferredImportsForm::Object)
    {
        return marks;
    }
    let template = allocator.alloc_str(&template);

    let Some(nodes) = template_nodes(
        allocator,
        template,
        path,
        metadata.preserve_whitespaces,
        metadata.interpolation,
        options,
    ) else {
        return marks;
    };
    let candidates = implicit_defer_candidates(
        &metadata,
        &nodes,
        std::vec::Vec::new(),
        None,
        options.angular_version,
        import_selector,
    );
    if has_unread_field {
        // Every entry is there already.
        marks.possible.retain(|name| {
            candidates.as_ref().is_none_or(|candidates| !candidates.marked.contains(name))
        });
    } else if super::defer_resolver::template_has_defer_block(&nodes) {
        let is_unknown = |name: &Ident<'_>| {
            metadata
                .import_refs
                .iter()
                .any(|import| import.key == *name && import_selector(import).is_none())
        };
        marks.possible.extend(entries.filter(is_unknown));
    }
    marks.known = candidates.map_or_else(std::vec::Vec::new, |candidates| candidates.marked);
    marks
}

/// What each `@defer` block uses, with the block's span.
type DeferBlockDependencies<'a> = std::vec::Vec<(Span, std::vec::Vec<Ident<'a>>)>;

/// Moves the `imports` entries a component's template matches only inside
/// `@defer` blocks out of its eager dependencies, as ngc does in both its full
/// and partial compilations (#313). Returns what each block uses, keyed by the
/// block's span, when the blocks get their own dependency functions, and the
/// names now lazy-loaded, which join `metadata.deferred_imports`. Needs
/// cross-file analysis for the selectors. Under HMR the blocks' functions name
/// eager dependencies only, like ngc's (`canDeferDeps`).
///
/// `candidates` are the classes of a `deferredImports` array whose use is known,
/// and `own`, the component itself, when a `@defer` block uses it: with nothing
/// else to resolve, its blocks still get a function that lists it.
fn resolve_implicit_defer<'a>(
    metadata: &mut ComponentMetadata<'a>,
    nodes: &[crate::ast::r3::R3Node<'a>],
    mut candidates: std::vec::Vec<super::defer_resolver::Candidate<'a>>,
    own: Option<Ident<'a>>,
    options: &TransformOptions,
    import_selector: Option<ImportSelector<'_>>,
    can_defer: Option<CanDefer<'_>>,
) -> (Option<DeferBlockDependencies<'a>>, Vec<String>) {
    let mut implicitly_deferred_imports = Vec::new();
    // What each `@defer` block uses, keyed by the block's span, when its own
    // dependency function can be built (see below).
    let mut defer_block_dependencies = None;
    // An explicit `deferredImports` whose classes aren't known keeps the
    // shared function.
    let has_known = candidates.len() > usize::from(own.is_some());
    let has_block_functions = !options.jit && (metadata.deferred_imports.is_empty() || has_known);
    // Without block functions the blocks read `dependencies`. The runtime
    // finds the component itself there when it resolves `imports`.
    if has_block_functions
        && (has_known
            || own.is_some()
                && (options.compilation_mode.is_partial()
                    || metadata.declaration_list_emit_mode
                        == super::metadata::DeclarationListEmitMode::Direct))
    {
        super::defer_resolver::order_candidates(&mut candidates, 0, options.angular_version);
        defer_block_dependencies =
            super::defer_resolver::defer_block_dependencies(nodes, &candidates);
    }
    if let Some(import_selector) = import_selector
        && let Some(can_defer) = can_defer
        && let Some(DeferCandidates { candidates, block_only, marked }) = implicit_defer_candidates(
            metadata,
            nodes,
            candidates,
            own,
            options.angular_version,
            import_selector,
        )
    {
        // ngc's `DeferredSymbolTracker.canDefer`, over the whole file: the
        // `imports` entries this component marks are handed over with the
        // name, and the ones other components mark are counted there. A
        // class two entries name is listed once (`seenDeps` in
        // `resolveAllDeferredDependencies`).
        let mut deferred = std::vec::Vec::new();
        if !options.hmr && !options.only_explicit_defer_dependency_imports {
            for &name in &block_only {
                if !deferred.contains(&name) && marked.contains(&name) && can_defer(&name, &marked)
                {
                    deferred.push(name);
                }
            }
        }
        // ngc's full compilation gives each `@defer` block its own dependency
        // function (`DeferBlockDepsEmitMode.PerBlock`) listing what the
        // block's main content uses: a dynamic `import()` for a lazy
        // dependency and a plain reference for an eager one
        // (`resolveDeferBlocks` and `compileDeferBlocks` in its component
        // `handler.ts`). An `imports` entry whose selector is unknown is left
        // out; it stays eager, and `dependencies` already provides it to the
        // block.
        if has_block_functions {
            defer_block_dependencies =
                super::defer_resolver::defer_block_dependencies(nodes, &candidates);
        }
        if let Some(blocks) = &defer_block_dependencies {
            // `resolveAllDeferredDependencies` lists the lazy dependencies of
            // `setClassMetadataAsync` block by block.
            deferred.sort_by_key(|name| {
                blocks.iter().flat_map(|(_, dependencies)| dependencies).position(|d| d == name)
            });
        }
        // `dependencies` lists only what the template uses eagerly
        // (`handleDependencyCycles` in ngc's component `handler.ts`). With a
        // dependency function per block, an entry used only inside `@defer`
        // blocks leaves it even when it can't be lazy-loaded: the blocks'
        // functions provide it. Otherwise only the deferred entries leave.
        // With HMR all stay: they have to fit whatever template comes next.
        let removed = if defer_block_dependencies.is_some() && !options.hmr {
            &block_only
        } else {
            &deferred
        };
        if !removed.is_empty() {
            let is_removed = |name: &str| removed.iter().any(|d| d.as_str() == name);
            metadata.imports.retain(|name| !is_removed(name.as_str()));
            metadata.import_refs.retain(|import| !is_removed(import.key.as_str()));
            if let Some(OutputExpression::LiteralArray(raw_imports)) = &mut metadata.raw_imports {
                let mut classes = metadata.import_entry_classes.iter();
                raw_imports.entries.retain(|_| {
                    !classes.next().copied().flatten().is_some_and(|(name, _)| is_removed(&name))
                });
                // Nothing left to resolve at runtime: like a standalone
                // component without `imports`, it gets no `dependencies`
                // but itself.
                if raw_imports.entries.is_empty()
                    && defer_block_dependencies.is_some()
                    && metadata.standalone
                {
                    metadata.raw_imports = None;
                    metadata.declaration_list_emit_mode =
                        super::metadata::DeclarationListEmitMode::Direct;
                }
            }
        }
        if !deferred.is_empty() {
            implicitly_deferred_imports = deferred.iter().map(ToString::to_string).collect();
            metadata.deferred_imports.extend(deferred);
        }
    }
    (defer_block_dependencies, implicitly_deferred_imports)
}

/// ngtsc's checks of `@Component.deferredImports` against the target Angular
/// version and the `name` of each `@defer` block, outer blocks first (`blocks`,
/// from `defer_block_names`). From v22.2 the field maps block names to their
/// dependencies (`deferredImports` and `resolveDeferBlocks` in ngtsc's
/// component `handler.ts`); before, it is an array and `name` is an unknown
/// trigger, which the template parser reports.
fn deferred_imports_diagnostics(
    metadata: &ComponentMetadata<'_>,
    blocks: &[(Span, Option<Ident<'_>>)],
    angular_version: Option<AngularVersion>,
) -> Vec<OxcDiagnostic> {
    use super::metadata::DeferredImportsForm;
    let mut diagnostics = Vec::new();
    // Without `deferredImports`, ngtsc reports the class.
    let span = metadata.deferred_imports_span.unwrap_or(metadata.class_span);
    let error = |code: ErrorCode, message: String| ng_error(code, message).with_label(span);
    match metadata.deferred_imports_form {
        Some(DeferredImportsForm::Array)
            if angular_version.is_none_or(|v| v.requires_named_deferred_imports()) =>
        {
            diagnostics.push(error(
                ErrorCode::ValueHasWrongType,
                "'deferredImports' must be an object mapping block names to dependency arrays."
                    .into(),
            ));
            return diagnostics;
        }
        Some(DeferredImportsForm::Object)
            if !angular_version.is_none_or(|v| v.supports_named_deferred_imports()) =>
        {
            diagnostics.push(error(
                ErrorCode::ValueHasWrongType,
                "'deferredImports' must be an array of components, directives, or pipes.".into(),
            ));
            return diagnostics;
        }
        _ => {}
    }
    let by_block = &metadata.deferred_imports_by_block;
    for (_, name) in blocks {
        match (metadata.deferred_imports_form, name) {
            (Some(DeferredImportsForm::Object), None) => {
                diagnostics.push(error(
                    ErrorCode::DeferBlockMissingNameParameter,
                    "@defer block must specify a 'name' parameter (e.g. '@defer (name blockName)') \
                     when 'deferredImports' is defined."
                        .into(),
                ));
            }
            (Some(DeferredImportsForm::Object), Some(name))
                if !by_block.iter().any(|(block, _)| block == name) =>
            {
                diagnostics.push(error(
                    ErrorCode::DeferBlockUnknownNameParameter,
                    format!(
                        "The 'name' parameter references block '{name}' which is missing from \
                         '@Component.deferredImports'."
                    ),
                ));
            }
            // It can't be read.
            (None, Some(_)) if metadata.deferred_imports_span.is_some() => {}
            (None | Some(DeferredImportsForm::Array), Some(_)) => {
                diagnostics.push(error(
                    ErrorCode::DeferBlockInvalidNameParameter,
                    "The 'name' parameter can only be used when '@Component.deferredImports' is \
                     defined."
                        .into(),
                ));
            }
            _ => {}
        }
    }
    diagnostics
}

/// What each `@defer` block loads when `@Component.deferredImports` maps
/// block names to dependencies: the list its `name` picks, as written, as
/// ngtsc's local compilation gives it (`DeferBlockDepsEmitMode.PerBlock`),
/// but only those that the block's own content uses, as the full compilation
/// does: another one belongs to a nested block, or to none. A class whose use
/// isn't known (`uses`) stays. `blocks` come from `defer_block_names`, and each
/// has a known name (`deferred_imports_diagnostics`).
fn named_defer_block_dependencies<'a>(
    metadata: &ComponentMetadata<'a>,
    nodes: &[crate::ast::r3::R3Node<'a>],
    uses: &DeferredUses<'a>,
    blocks: &[(Span, Option<Ident<'a>>)],
) -> DeferBlockDependencies<'a> {
    let used = super::defer_resolver::defer_block_dependencies(nodes, &uses.candidates);
    blocks
        .iter()
        .enumerate()
        .map(|(index, (span, name))| {
            let listed = metadata
                .deferred_imports_by_block
                .iter()
                .filter(|(block, _)| Some(*block) == *name)
                .flat_map(|(_, classes)| classes)
                .copied();
            let mut dependencies = std::vec::Vec::new();
            if let Some((_, used)) = used.as_ref().and_then(|blocks| blocks.get(index)) {
                let listed: std::vec::Vec<_> =
                    listed.clone().filter_map(|class| uses.known(&class)).collect();
                dependencies.extend(used.iter().filter(|class| listed.contains(class)));
            }
            for class in listed {
                if !dependencies.contains(&class)
                    && (used.is_none() || uses.known(&class).is_none())
                {
                    dependencies.push(class);
                }
            }
            (*span, dependencies)
        })
        .collect()
}

/// Names the classes that `deferredImports` has from a list of another file by an import for
/// each, as ngtsc does (`i1.X`).
#[cfg(feature = "cross_file_elision")]
fn name_foreign_deferred<'a>(
    allocator: &'a Allocator,
    metadata: &mut ComponentMetadata<'a>,
    deferred: &mut DeferredScope,
    (analyzer, path, source): (&super::cross_file_elision::CrossFileAnalyzer, &str, &str),
    namespaces: &mut NamespaceRegistry<'a>,
) {
    use crate::ng_module::module_with_providers::{Answer, NamedClass, Question, Use};
    for (key, target) in std::mem::take(&mut metadata.deferred_foreign_refs) {
        let question = Question { namespace: None, name: "", r#use: Use::Class(&target) };
        let class = match analyzer.read_imported_ref(path.as_ref(), source, &question) {
            Some(Answer::Classes { mut classes, .. }) => classes.pop(),
            _ => None,
        };
        let import = class.map(|class| {
            let ident = |name: &str| Ident::from(allocator.alloc_str(name));
            let (namespace, name) = match class {
                NamedClass::Local(name) => (None, ident(&name)),
                NamedClass::Module { specifier, name } => {
                    (Some(namespaces.get_or_assign(&ident(&specifier))), ident(&name))
                }
            };
            let key = namespace.map_or(name, |namespace| ident(&format!("{namespace}.{name}")));
            let span = metadata.deferred_imports_span.unwrap_or_default();
            ImportRef { key, namespace, name, span, is_forward_reference: false }
        });
        for name in deferred.classes.iter_mut().flat_map(|class| &mut class.keys) {
            if let Some(import) = &import
                && *name == key.as_str()
            {
                *name = import.key.to_string();
            }
        }
        let lists = metadata.deferred_imports_by_block.iter_mut().map(|(_, classes)| classes);
        for list in lists.chain([&mut metadata.deferred_import_list]) {
            let Some(index) = list.iter().position(|other| *other == key) else { continue };
            match import {
                Some(import) => list[index] = import.key,
                None => {
                    list.remove(index);
                }
            }
        }
        metadata.deferred_import_refs.extend(import);
    }
}

/// `blocks`, what each of the `defer_blocks` loads, with the classes of a `deferredImports` array
/// whose use isn't known. A function that all blocks share can load those that the array names
/// itself, without `blocks`.
fn with_deferred_list<'a>(
    metadata: &ComponentMetadata<'a>,
    uses: &DeferredUses<'a>,
    defer_blocks: &[(Span, Option<Ident<'a>>)],
    blocks: Option<DeferBlockDependencies<'a>>,
) -> Option<DeferBlockDependencies<'a>> {
    let list = &metadata.deferred_import_list;
    if blocks.is_none() && list.iter().all(|class| metadata.deferred_imports.contains(class)) {
        return blocks;
    }
    let mut blocks = blocks.unwrap_or_else(|| {
        let implicit = || metadata.deferred_imports.iter().filter(|class| !list.contains(class));
        defer_blocks.iter().map(|(span, _)| (*span, implicit().copied().collect())).collect()
    });
    for (_, dependencies) in &mut blocks {
        for class in list {
            if !dependencies.contains(class) && uses.known(class).is_none() {
                dependencies.push(*class);
            }
        }
    }
    Some(blocks)
}

/// Lists the lazy classes block by block, like `resolveAllDeferredDependencies` for
/// `setClassMetadataAsync`. Those that no block loads stay, last: ngtsc leaves them out, and its
/// class metadata then reads a name whose import is gone.
fn order_lazy_classes<'a>(
    metadata: &mut ComponentMetadata<'a>,
    blocks: Option<&DeferBlockDependencies<'a>>,
) {
    let Some(blocks) = blocks else { return };
    metadata.deferred_imports.sort_by_key(|class| {
        let mut loaded = blocks.iter().flat_map(|(_, classes)| classes);
        loaded.position(|other| other == class).unwrap_or(usize::MAX)
    });
}

/// What a component lists of its scope, as `resolve` in ngtsc's component `handler.ts` finds it.
struct ScopedDependencies<'a> {
    /// The eager ones, with the component itself first if it uses itself.
    dependencies: std::vec::Vec<TemplateDependency<'a>>,
    defer_block_dependencies: Option<DeferBlockDependencies<'a>>,
    /// What the functions of the `@defer` blocks can read eagerly: a class of the scope, or an
    /// `ns.X` that `deferredImports` names.
    block_refs: std::vec::Vec<ImportRef<'a>>,
    implicitly_deferred_imports: Vec<String>,
}

/// The [`ScopedDependencies`] of the component `metadata`, whose template is `nodes`. The error is
/// one of ngtsc's, which stops at the first class that it can't import.
fn scoped_dependencies<'a>(
    allocator: &'a Allocator,
    scope: &StaticScope<'a>,
    metadata: &mut ComponentMetadata<'a>,
    nodes: &[crate::ast::r3::R3Node<'a>],
    resolve_defer: impl FnOnce(
        &mut ComponentMetadata<'a>,
        Option<ImportSelector<'_>>,
    ) -> (Option<DeferBlockDependencies<'a>>, Vec<String>),
    namer: &mut Namer<'_, 'a>,
) -> Result<ScopedDependencies<'a>, OxcDiagnostic> {
    metadata.import_refs = scope.refs(allocator);
    let (defer_block_dependencies, implicitly_deferred_imports) =
        resolve_defer(metadata, Some(&|import| scope.imported_class(import)));
    let mut dependencies = scope.dependencies(allocator, metadata, nodes, namer);
    dependencies
        .splice(0..0, std::mem::replace(&mut metadata.declarations, OxcVec::new_in(&allocator)));
    let listed = defer_block_dependencies.iter().flatten().flat_map(|(_, listed)| listed);
    let listed = listed.copied().filter(|name| !metadata.deferred_imports.contains(name));
    let mut block_refs = scope.block_refs(allocator, listed, namer);
    block_refs.extend(&metadata.deferred_import_refs);
    if let Some(error) = namer.unnamed.iter().position(|it| it.severity == Severity::Error) {
        return Err(namer.unnamed.swap_remove(error));
    }
    Ok(ScopedDependencies {
        dependencies,
        defer_block_dependencies,
        block_refs,
        implicitly_deferred_imports,
    })
}

/// The `@Component.deferredImports` classes that `@defer` loads with a
/// dynamic `import()` (see [`FullCompilationResult::explicitly_deferred_imports`]):
/// an import of a class the template's blocks can load, unless HMR or JIT
/// needs the static import.
fn explicitly_deferred_imports(
    metadata: &ComponentMetadata<'_>,
    has_defer_block: bool,
    options: &TransformOptions,
    import_map: &ImportMap<'_>,
) -> Vec<String> {
    if !has_defer_block || options.hmr || options.jit {
        return Vec::new();
    }
    metadata
        .deferred_import_mentions
        .iter()
        .filter(|name| {
            import_map.get(*name).is_some_and(|info| info.is_named_import && !info.is_type_only)
        })
        .map(ToString::to_string)
        .collect()
}

fn compile_component_full<'a>(
    allocator: &'a Allocator,
    template: &'a str,
    metadata: &mut ComponentMetadata<'a>,
    file_path: &str,
    lines: &LineIndex<'_>,
    options: &TransformOptions,
    view_queries: OxcVec<'a, R3QueryMetadata<'a>>,
    content_queries: OxcVec<'a, R3QueryMetadata<'a>>,
    class_lines: &mut ClassLines<'_>,
    pool_starting_index: u32,
    shared_pool: &mut SharedPool<'a>,
    namespace_registry: &mut NamespaceRegistry<'a>,
    import_map: &ImportMap<'a>,
    resolved_resources: Option<&ResolvedResources>,
    import_selector: Option<ImportSelector<'_>>,
    can_defer: Option<CanDefer<'_>>,
    component_scopes: Option<&dyn ComponentScopes>,
    file: Option<FileInfo<'_, 'a>>,
    // For an HMR update: whether the running component comes from this source, but for its
    // template and styles.
    hmr_update: Option<bool>,
    map_files: &mut MapFiles,
    // The errors found in the component so far, which come after those of the analysis, and what
    // `deferredImports` names.
    mut resolved: DeferredScope,
) -> Result<FullCompilationResult<'a>, Vec<OxcDiagnostic>> {
    use oxc_allocator::FromIn;

    let source = lines.text();
    let mut diagnostics = Vec::new();

    // Without this, the elements of foreign components would compile to plain elements.
    let syntax = TemplateSyntax::of(options.angular_version);
    if let Some(span) = metadata.foreign_imports.filter(|_| syntax.content_blocks) {
        diagnostics.push(
            OxcDiagnostic::error("'foreignImports' is not supported.").with_label(span).with_help(
                "Foreign components are an internal feature of Angular, which the types of \
                     '@angular/core' do not have.",
            ),
        );
        return Err(diagnostics);
    }

    // The decorator's `preserveWhitespaces` wins over the project-wide option
    // (`parseTemplateDeclaration` in ngtsc's component resources.ts). Written
    // back so the partial declaration carries the resolved value too.
    let preserve_whitespaces =
        metadata.preserve_whitespaces.or(options.preserve_whitespaces).unwrap_or(false);
    metadata.preserve_whitespaces = Some(preserve_whitespaces);

    // Stage 1: Parse HTML
    // Build parse options from component metadata
    // Angular always forces tokenizeExpansionForms: true in parseTemplate()
    let parse_options = ParseTemplateOptions {
        preserve_whitespaces,
        // Enable modern syntax features (block syntax, let declarations)
        enable_block_syntax: true,
        enable_let_syntax: true,
        // Always enable ICU expansion forms - Angular forces this in template.ts:152
        tokenize_expansion_forms: true,
        i18n_normalize_line_endings_in_icus: options.i18n_normalize_line_endings_in_icus
            || (metadata.template_url.is_none() && metadata.template_span.is_some()),
        syntax,
        interpolation: metadata.interpolation.map(InterpolationMarkers::to_owned),
        ..Default::default()
    };
    let parser = HtmlParser::with_options(allocator, template, file_path, &parse_options);
    let html_result = parser.parse();

    if !html_result.errors.is_empty() {
        if !resolved.errors.is_empty() {
            return Err(resolved.errors);
        }
        let template_origin =
            TemplateOrigin::of_component(metadata, template, file_path, lines, resolved_resources);
        diagnostics.extend(html_parse_error_diagnostics(&html_result.errors, &template_origin));
        return Err(diagnostics);
    }

    // Stage 1.5: Remove whitespace if not preserving
    // This must happen before R3 transform, matching Angular's pipeline
    let untrimmed: &'a [crate::ast::html::HtmlNode<'a>] = allocator.alloc(html_result.nodes);
    let nodes = if parse_options.preserve_whitespaces {
        untrimmed
    } else {
        // Apply whitespace removal with preserveSignificantWhitespace=true
        // (Angular uses true for template compilation, false for message extraction)
        let processed = remove_whitespaces(allocator, untrimmed, true);
        // We need to leak this to get a reference with the right lifetime
        // since we're in a function that returns Result
        allocator.alloc(processed) as &_
    };

    // Stage 2: Transform HTML to R3 AST
    let r3_transform_options = R3TransformOptions {
        collect_comment_nodes: parse_options.collect_comment_nodes,
        angular_version: options.angular_version,
        enable_i18n_legacy_message_id_format: options.enable_i18n_legacy_message_id_format,
        i18n_trims_message_ids: !options.i18n_preserve_whitespace_for_legacy_extraction,
        i18n_message_spans: options.sourcemap,
    };
    let transformer = HtmlToR3Transform::new(allocator, template, r3_transform_options)
        .with_interpolation(metadata.interpolation)
        .with_untrimmed_nodes(untrimmed)
        .with_raw_literal(raw_template_literal(
            allocator,
            metadata,
            template,
            source,
            resolved_resources,
        ));
    let r3_result = transformer.transform(nodes);

    // ngtsc reports what is wrong with the features of a template before its own errors, which
    // it only finds when it type-checks the component. With one of these, it doesn't.
    if let Some(span) = metadata.animations_span
        && options.angular_version.is_none_or(|v| v.rejects_mixed_animations())
        && crate::directive::template_uses_animations(&r3_result.nodes)
    {
        diagnostics.push(
            ng_error(
                ErrorCode::ComponentAnimationsConflict,
                "A component cannot have both the '@Component.animations' property (legacy \
                 animations) and use 'animate.enter' or 'animate.leave' in the template.",
            )
            .with_label(span),
        );
    }

    if r3_result.has_content_blocks {
        let template_origin =
            TemplateOrigin::of_component(metadata, template, file_path, lines, resolved_resources);
        misplaced_content_block_diagnostics(
            &r3_result.nodes,
            template,
            &template_origin,
            &mut diagnostics,
        );
    }
    if !diagnostics.is_empty() {
        return Err(diagnostics);
    }

    // `@defer` blocks with their `name`, outer blocks first.
    let defer_blocks = super::defer_resolver::defer_block_names(&r3_result.nodes);
    diagnostics.append(&mut resolved.errors);
    if !resolved.is_final {
        diagnostics.extend(deferred_imports_diagnostics(
            metadata,
            &defer_blocks,
            options.angular_version,
        ));
    }
    if !diagnostics.is_empty() {
        return Err(diagnostics);
    }

    // The parse errors come last, with those of the type check.
    if !r3_result.errors.is_empty() || !resolved.classes.is_empty() {
        let template_origin =
            TemplateOrigin::of_component(metadata, template, file_path, lines, resolved_resources);
        diagnostics.extend(html_parse_error_diagnostics(&r3_result.errors, &template_origin));
        let check = UseCheck {
            is_by_block: metadata.deferred_imports_form
                == Some(super::metadata::DeferredImportsForm::Object),
            checks_bodies: options.checks_template_bodies(),
        };
        let errors = eager_uses(&r3_result.nodes, &resolved.classes, check);
        if !errors.is_empty() {
            let mut locator = TemplateLocator::new(&template_origin);
            let errors = errors.into_iter();
            diagnostics.extend(errors.map(|(span, error)| locator.locate(error, template, span)));
        }
        if !diagnostics.is_empty() {
            return Err(diagnostics);
        }
    }
    // With block names, each block loads its own list, and no `imports`
    // entry is deferred: ngtsc doesn't bind the template to find what only
    // `@defer` uses (`resolveDeferBlocks` in its component `handler.ts`).
    //
    // The dependency functions name classes of the file. An update of a component from another
    // source cannot tell which of them it is passed, so it has no functions: the live
    // `dependencies` hold every class.
    let has_defer_functions = hmr_update.unwrap_or(true);
    let classes = std::mem::take(&mut resolved.classes);
    let mut deferred_uses = if options.jit || !has_defer_functions || defer_blocks.is_empty() {
        DeferredUses::default()
    } else {
        DeferredUses::new(allocator, classes, &metadata.deferred_imports, options.angular_version)
    };
    let named_defer_blocks = (metadata.deferred_imports_form
        == Some(super::metadata::DeferredImportsForm::Object))
    .then(|| {
        (!options.jit && has_defer_functions).then(|| {
            named_defer_block_dependencies(
                metadata,
                &r3_result.nodes,
                &deferred_uses,
                &defer_blocks,
            )
        })
    });
    let explicitly_deferred_imports =
        explicitly_deferred_imports(metadata, !defer_blocks.is_empty(), options, import_map);

    // A standalone component is the first entry of its own scope, with its
    // selector, or `ng-component` when it has none
    // (`StandaloneComponentScopeReader`): it is a dependency when its template
    // uses it. At runtime `ɵɵgetComponentDepsFactory` adds it to `imports`.
    let own = (metadata.standalone
        && (options.compilation_mode.is_partial()
            || options.resolves_scopes()
            || metadata.raw_imports.is_none()
            || metadata.imports_provably_empty
            || !defer_blocks.is_empty()))
    .then(|| {
        let selector = metadata.selector.as_ref().map_or("ng-component", |s| s.as_str());
        let selectors = crate::pipeline::selector::CssSelector::parse(selector);
        (metadata.class_name, super::defer_resolver::CandidateUse::Selectors(selectors))
    });
    let own_use = own
        .as_ref()
        .map_or_else(Default::default, |own| super::defer_resolver::own_use(&r3_result.nodes, own));
    // With `deferredImports`, a block's function lists only what that gives the
    // block, so the block needs the component among the eager ones. The function
    // for an array lists the component too when the use of the classes is known.
    let lists_own = match metadata.deferred_imports_form {
        None => true,
        Some(super::metadata::DeferredImportsForm::Array) => !deferred_uses.candidates.is_empty(),
        Some(super::metadata::DeferredImportsForm::Object) => false,
    };
    if own_use.eager || (own_use.deferred && !lists_own) {
        let itself = own_dependency(allocator, metadata);
        metadata.declarations.insert(0, itself);
    }
    let own = own.filter(|_| own_use.deferred);
    let own_name = own.as_ref().map(|(name, _)| *name);
    // What the blocks can use, but for `imports`.
    let mut candidates = std::vec::Vec::new();
    if metadata.deferred_imports_form == Some(super::metadata::DeferredImportsForm::Array) {
        candidates.append(&mut deferred_uses.candidates);
    }
    candidates.extend(own);

    // Resolve stylesheet `<link>`s the preparser collected (`_extractTemplateStyleUrls`):
    // they compile to styles like decorator `styleUrls` (handler.ts resolves both through
    // `resourceLoader`), so they come right after those. The template's `<style>`s come
    // last, after the decorator's `styles`.
    let mut missing_link_urls = Vec::new();
    let template_style_urls: Vec<String> = if options.external_runtime_styles {
        add_external_styles(
            allocator,
            metadata,
            r3_result.style_urls.iter().copied(),
            file_path,
            options,
        );
        Vec::new()
    } else {
        r3_result.style_urls.iter().map(ToString::to_string).collect()
    };
    if let Some(resources) = resolved_resources
        && !options.external_runtime_styles
    {
        let mut linked = std::vec::Vec::new();
        for style_url in &r3_result.style_urls {
            if let Some(style_contents) = resources.styles.get(style_url.as_str()) {
                // Read like `templateUrl` files: without a leading BOM.
                let read = |style: &String| Ident::from_in(strip_bom(style), allocator);
                linked.extend(style_contents.iter().map(read));
            } else {
                missing_link_urls.push(style_url.to_string());
            }
        }
        if !linked.is_empty() {
            let own = metadata.styles.split_off(metadata.url_styles_len);
            metadata.styles.extend(linked);
            metadata.styles.extend(own);
        }
    }
    let first_template_style = metadata.styles.len();
    metadata.styles.extend(r3_result.styles.iter().copied());
    let template_url = metadata.template_url.filter(|_| resolved_resources.is_some());
    let unprocessed_styles = use_processed_styles(
        allocator,
        &mut metadata.styles[first_template_style..],
        template_url.as_ref().map(Ident::as_str),
        options,
    );

    // The `<ng-content>` selectors for the `.d.ts`, whatever the mode.
    let ng_content_selectors: Vec<String> =
        r3_result.ng_content_selectors.iter().map(|s| s.to_string()).collect();

    // `imports` entries matched only inside `@defer` are lazy-loaded, as in ngc's full and partial
    // compilation (#313).
    let resolve_defer = |metadata: &mut ComponentMetadata<'a>,
                         import_selector: Option<ImportSelector<'_>>| {
        let (blocks, implicitly_deferred_imports) = match named_defer_blocks {
            Some(blocks) => (blocks, std::vec::Vec::new()),
            None => resolve_implicit_defer(
                metadata,
                &r3_result.nodes,
                candidates,
                own_name,
                options,
                import_selector,
                can_defer,
            ),
        };
        let blocks = if options.jit || !has_defer_functions {
            blocks
        } else {
            with_deferred_list(metadata, &deferred_uses, &defer_blocks, blocks)
        };
        order_lazy_classes(metadata, blocks.as_ref());
        (blocks, implicitly_deferred_imports)
    };
    let mut namer = Namer {
        scopes: component_scopes,
        registry: namespace_registry,
        version: options.angular_version,
        class_end: metadata.class_span.end,
        unnamed: Vec::new(),
        span: metadata.class_name_span,
        reads_later: !options.compilation_mode.is_partial(),
    };

    // Partial mode stops here. Its declaration carries the template as a
    // verbatim string for the linker to compile at consumer build time, but
    // ngtsc still parses it first: its template errors are reported and
    // `compilePartial` emits nothing for the class (handler.ts). Its `@defer`
    // blocks are resolved as in a full compilation, and the declaration
    // carries their dependency functions (`deferBlockDependencies`).
    if matches!(options.compilation_mode, crate::CompilationMode::Partial) {
        let scope = StaticScope::read(
            allocator,
            metadata,
            component_scopes,
            import_map,
            file,
            options.angular_version,
        );
        let ScopedDependencies {
            dependencies,
            defer_block_dependencies,
            block_refs,
            implicitly_deferred_imports,
        } = scoped_dependencies(
            allocator,
            &scope,
            metadata,
            &r3_result.nodes,
            resolve_defer,
            &mut namer,
        )
        .map_err(|error| vec![error])?;
        // A `deferredImports` array (before v22.2) gives every block all its
        // classes. Without `deferBlockDependencies`, the linker would leave
        // the blocks no dependency function to load them (#654).
        let defer_block_dependencies = defer_block_dependencies.or_else(|| {
            (!metadata.deferred_imports.is_empty()).then(|| {
                defer_blocks
                    .iter()
                    .map(|(span, _)| (*span, metadata.deferred_imports.iter().copied().collect()))
                    .collect()
            })
        });
        let mut warnings = namer.unnamed;
        warnings.extend(scope.warnings(metadata, true));
        let defer_block_dependencies: std::vec::Vec<_> = defer_block_dependencies
            .unwrap_or_default()
            .into_iter()
            .map(|(_, dependencies)| {
                super::defer_resolver::compile_defer_block_resolver(
                    allocator,
                    &dependencies,
                    &metadata.deferred_imports,
                    &block_refs,
                    import_map,
                )
            })
            .collect();
        // ngtsc emits an inline string or template literal as the source node
        // (`inlineTemplateLiteralExpression`), so a template with text outside
        // ASCII keeps its source text rather than being escaped.
        let template_source = metadata
            .template_span
            .filter(|_| {
                !template.is_ascii()
                    && metadata.template.as_ref().map(Ident::as_str) == Some(template)
            })
            .and_then(|span| source.get(span.start as usize - 1..span.end as usize + 1))
            .map(|text| &*allocator.alloc_str(text));
        let template_positions = if options.sourcemap {
            TemplatePositions::of_component(
                metadata,
                template,
                file_path,
                lines,
                options.root_dirs.as_deref(),
                resolved_resources,
                map_files,
            )
        } else {
            TemplatePositions::Unknown
        };
        let mut result = compile_component_partial(
            allocator,
            namespace_registry.angular_core_ns().as_str(),
            template,
            template_source,
            crate::partial::component::template_has_blocks(template, &r3_result.nodes),
            metadata,
            &view_queries,
            &content_queries,
            &defer_block_dependencies,
            &dependencies,
            options.angular_version,
            pool_starting_index,
            namespace_registry,
            &JsEmitter::new()
                .for_version(options.angular_version)
                .with_marks(options.sourcemap)
                .with_class_names(map_files.class_names.as_ref()),
            template_positions,
        );
        result.warnings = warnings;
        result.implicitly_deferred_imports = implicitly_deferred_imports;
        result.explicitly_deferred_imports = explicitly_deferred_imports;
        result.template_style_urls = template_style_urls;
        result.missing_link_urls = missing_link_urls;
        result.unprocessed_styles = unprocessed_styles;
        result.ng_content_selectors = ng_content_selectors;
        return Ok(result);
    }

    // Stage 3-5: Ingest and compile
    // Build ingest options from metadata and transform options
    let component_name_atom = Ident::from_in(metadata.class_name.as_str(), &allocator);

    // A full ngtsc build compiles the template in DomOnly mode when the
    // component is standalone and nothing in its template scope matches
    // (`hasDirectiveDependencies` in
    // angular/packages/compiler-cli/src/ngtsc/annotations/component/src/handler.ts,
    // read by `compileComponentFromMetadata`). Its local mode assumes
    // dependencies, since it cannot see the imported classes. Without a static
    // scope, OXC can prove the scope empty only when `imports` and
    // `deferredImports` are absent or `[]`: a standalone scope then holds just
    // the component itself (`own_use` above). Anything less certain stays Full,
    // which works for every template.
    //
    // Note: DomOnly mode is always used for host bindings (separate code path).
    let mut scope_warnings = Vec::new();
    let static_scope = if options.resolves_scopes() {
        let nodes = &r3_result.nodes;
        StaticScope::read_whole(allocator, metadata, nodes, import_map, file, &mut namer)
            .map_err(|warnings| scope_warnings = warnings)
            .ok()
    } else {
        None
    };
    let is_scope_unused = match &static_scope {
        Some(scope) => {
            metadata.deferred_imports.is_empty()
                && metadata.deferred_import_list.is_empty()
                && !scope.uses_directives(&r3_result.nodes)
        }
        None => metadata.imports_provably_empty,
    };
    let mode = if metadata.standalone
        && is_scope_unused
        && !options.jit
        && options.angular_version.is_none_or(|v| v.supports_dom_only_templates())
        && !own_use.eager
        && !own_use.deferred
        && !own_use.selectorless
    {
        TemplateCompilationMode::DomOnly
    } else {
        TemplateCompilationMode::Full
    };

    let (defer_block_dependencies, implicitly_deferred_imports, import_refs) = match &static_scope {
        Some(scope) => {
            let scoped = scoped_dependencies(
                allocator,
                scope,
                metadata,
                &r3_result.nodes,
                resolve_defer,
                &mut namer,
            )
            .map_err(|error| vec![error])?;
            metadata.declarations.extend(scoped.dependencies);
            (scoped.defer_block_dependencies, scoped.implicitly_deferred_imports, scoped.block_refs)
        }
        None => {
            // What a block's dependency function can read eagerly: an `imports`
            // entry, or an `ns.X` that `deferredImports` names.
            let import_refs: std::vec::Vec<_> = metadata
                .import_refs
                .iter()
                .chain(&metadata.deferred_import_refs)
                .copied()
                .collect();
            let (blocks, implicitly_deferred_imports) =
                resolve_defer(metadata, import_selector.filter(|_| has_defer_functions));
            (blocks, implicitly_deferred_imports, import_refs)
        }
    };

    // Build the deferrable-dependencies resolver from
    // `@Component.deferredImports`.
    //
    // OXC is a single-file (local) compiler, so we use Angular's PerComponent
    // emit mode for defer dependencies: a single shared resolver function is
    // generated from the component's `deferredImports: [...]` array and
    // wired into every `ɵɵdefer(...)` call. The runtime invokes it lazily,
    // the first time any defer block triggers.
    //
    // Issue: voidzero-dev/oxc-angular-compiler#289 — previously the resolver
    // was omitted entirely, leaving `ɵɵdefer(...)` with no dependency
    // argument and no `import(...)` calls in the output, so `@defer` did no
    // code-splitting.
    //
    // Note: Angular's full compilation mode also derives deferrable symbols
    // from `imports: [...]` by matching template selectors against imported
    // directive classes (`resolveAllDeferredDependencies`). OXC does that
    // above when cross-file analysis is available (#313), with one dependency
    // function per block, and otherwise follows Angular's local path, which
    // requires explicit `deferredImports`.
    // Computed once and reused below: the resolver decision and the eventual
    // `setClassMetadataAsync` gate both depend on whether the template uses
    // `@defer`.
    let has_defer_block = super::defer_resolver::template_has_defer_block(&r3_result.nodes);
    // ngtsc's `addFeatures` adds `ɵɵAnimationsFeature()` on v20.2.0 to v20.3.0
    // when the template uses `animate.leave`, and so does an HMR update.
    let template_animations_feature =
        options.angular_version.is_some_and(|v| v.needs_animations_feature())
            && crate::directive::template_uses_animate_leave(&r3_result.nodes);

    // With HMR, ngtsc loads nothing lazily (`canDeferDeps`): an `import()` in an update module
    // would resolve against that module, not the file.
    let defer_resolver_fn = if metadata.deferred_imports.is_empty()
        || !has_defer_block
        || !has_defer_functions
        || defer_block_dependencies.is_some()
    {
        None
    } else if options.hmr {
        super::defer_resolver::compile_defer_block_resolver(
            allocator,
            &metadata.deferred_imports,
            &[],
            &import_refs,
            import_map,
        )
    } else {
        super::defer_resolver::build_defer_resolver_expression(allocator, metadata, import_map)
    };

    // When we have a resolver, switch to PerComponent emit mode so the
    // ingest stage threads `all_deferrable_deps_fn` into each `DeferOp`.
    // Without a resolver, the existing PerBlock-vs-JIT behavior stays in
    // place (and `all_deferrable_deps_fn = None`). Per-block dependencies
    // never come with a resolver, so they get PerBlock.
    let defer_block_deps_emit_mode = if defer_resolver_fn.is_some()
        || (!has_defer_functions && !metadata.deferred_imports.is_empty() && has_defer_block)
    {
        DeferBlockDepsEmitMode::PerComponent
    } else if options.jit {
        DeferBlockDepsEmitMode::PerComponent
    } else {
        DeferBlockDepsEmitMode::PerBlock
    };

    // Angular's `enableTemplateSourceLocations`, which ngtsc reads only for
    // full compilation (the linker hard-codes it off). The path and source
    // come from `ComponentDecoratorHandler.analyze`; with neither, the phase
    // does nothing.
    let template_source = if options.enable_template_source_locations
        && matches!(options.compilation_mode, crate::CompilationMode::Full)
        && super::source_locations::supports_attach_source_locations(options.angular_version)
    {
        super::source_locations::template_source(
            allocator,
            metadata,
            template,
            file_path,
            source,
            options.root_dirs.as_deref(),
            options.use_case_sensitive_file_names,
            resolved_resources,
        )
    } else {
        None
    };
    let enable_debug_locations = template_source.is_some();
    let (relative_template_path, template_source) = template_source.unzip();

    // The names of `goog.getMsg` messages contain it. With no root dirs, keep the path as given.
    let relative_context_file_path = options
        .root_dirs
        .as_deref()
        .and_then(|roots| super::source_locations::shortest_relative_path(file_path, roots));
    let relative_context_file_path = Some(Ident::from_in(
        relative_context_file_path.as_deref().unwrap_or(file_path),
        &allocator,
    ));

    let ingest_options = IngestOptions {
        mode,
        relative_context_file_path,
        i18n_use_external_ids: options.i18n_use_external_ids,
        defer_block_deps_emit_mode,
        relative_template_path,
        enable_debug_locations,
        template_source,
        mapped_template: options.sourcemap.then_some(template),
        // PerComponent mode: pass the shared resolver expression so the
        // ingest stage attaches it to every defer block's create op.
        all_deferrable_deps_fn: defer_resolver_fn,
        // PerBlock mode: each block's own dependency function, if any.
        defer_blocks: defer_block_dependencies
            .unwrap_or_default()
            .into_iter()
            .map(|(span, dependencies)| {
                let deps_fn = super::defer_resolver::compile_defer_block_resolver(
                    allocator,
                    &dependencies,
                    if options.hmr { &[] } else { &metadata.deferred_imports },
                    &import_refs,
                    import_map,
                );
                (span, deps_fn)
            })
            .collect(),
        // Use the shared pool starting index to avoid duplicate constant names
        // when compiling multiple components in the same file
        pool_starting_index,
        // Pass Angular version for feature-gated instruction selection
        angular_version: options.angular_version,
        legacy_optional_chaining: options.legacy_optional_chaining,
    };

    let mut job = ingest_component_with_options(
        &allocator,
        component_name_atom,
        r3_result.nodes,
        ingest_options,
    );
    job.core_namespace = namespace_registry.angular_core_ns();
    // Reuse the literals the file's earlier classes pooled, and avoid the names
    // they claimed: ngtsc compiles the whole file with one constant pool. They are handed on only once this
    // component compiled, as a failed one does not move `shared_pool_index`.
    job.pool.inherit_shared(shared_pool.share());

    // BEFORE template compilation: Pool query predicates, then the host
    // bindings' constants, then the selector attrs, as Angular's
    // `compileComponentFromMetadata` runs `baseDirectiveFields` before it
    // pools the attrs and ingests the template.
    //
    // Order matters: upstream ngtsc pools **content queries first, then
    // view queries** (compiler/src/render3/view/compiler.ts emits
    // `contentQueries:` before `viewQuery:` in the metadata object, and
    // pools predicates in the same order). Reversing this swaps the
    // `_c<N>` indices visible in the emitted query calls — the runtime
    // still works either way but the emit diverges from upstream and
    // breaks goldens / source-anchored tooling.
    let content_queries_fn = if !content_queries.is_empty() {
        let fn_name = Some(metadata.class_name.as_str());
        Some(create_content_queries_function(
            &allocator,
            job.core_namespace.as_str(),
            content_queries.as_slice(),
            fn_name,
            Some(&mut job.pool),
            options.angular_version,
        ))
    } else {
        None
    };

    let view_query_fn = if !view_queries.is_empty() {
        let fn_name = Some(metadata.class_name.as_str());
        Some(create_view_queries_function(
            &allocator,
            job.core_namespace.as_str(),
            view_queries.as_slice(),
            fn_name,
            Some(&mut job.pool),
            options.angular_version,
        ))
    } else {
        None
    };

    // Compile host bindings (if any) in `baseDirectiveFields`, after the
    // queries. Their pool continues from the query predicates, and the
    // template's pool from theirs, as both are one pool in Angular.
    let query_constant_count = job.pool.len();
    let mut component_pool = job.pool.take_shared();
    let host_binding_output = compile_component_host_bindings(
        &allocator,
        job.core_namespace.as_str(),
        metadata,
        job.pool.next_name_index(),
        &mut component_pool,
        options.angular_version,
        options.legacy_optional_chaining,
    );
    job.pool.inherit_shared(component_pool);

    // Extract the result and update pool index if host bindings were compiled
    let (host_binding_result, host_binding_next_pool_index, host_binding_declarations) =
        match host_binding_output {
            Some(output) => {
                job.emit_errors.extend(output.result.errors);
                let declarations = output.result.declarations;
                let result = HostBindingCompilationResult {
                    host_binding_fn: output.result.host_binding_fn,
                    host_attrs: output.result.host_attrs,
                    host_vars: output.result.host_vars,
                    declarations: OxcVec::new_in(&allocator),
                    errors: Vec::new(),
                };
                (Some(result), Some(output.next_pool_index), declarations)
            }
            None => (None, None, OxcVec::new_in(&allocator)),
        };
    if let Some(index) = host_binding_next_pool_index {
        job.pool.continue_from(index);
    }

    // Pool the `attrs` const when the first selector has attributes, after
    // the host bindings and before the template. Only Angular before
    // v22.0.0-next.4 adds it, in `compileComponentFromMetadata` after
    // `baseDirectiveFields`.
    // See: packages/compiler/src/render3/view/compiler.ts (v21.2.x)
    let attrs_ref = if options.angular_version.is_some_and(|v| v.emits_selector_attrs()) {
        pool_selector_attrs(allocator, &mut job, metadata)
    } else {
        None
    };

    let compiled = compile_template(&mut job);

    if !job.emit_errors.is_empty() {
        let template_origin =
            TemplateOrigin::of_component(metadata, template, file_path, lines, resolved_resources);
        diagnostics.extend(emit_error_diagnostics(job.emit_errors, template, &template_origin));
        return Err(diagnostics);
    }

    // Stage 7: Generate ɵcmp/ɵfac definitions
    // The namespace registry is shared across all components in the file to ensure
    // consistent namespace assignments between factory generation and import statements.
    // Pass the pre-pooled attrs_ref so the attrs entry uses the correct constant index
    // The styles pool their long strings after the template's constants.
    let template_constant_count = job.pool.len();
    let definitions = generate_component_definitions(
        &allocator,
        metadata,
        options,
        &mut job,
        compiled.template_fn,
        host_binding_result,
        attrs_ref,
        view_query_fn,
        content_queries_fn,
        namespace_registry,
        template_animations_feature,
    );

    // Emit JavaScript
    let emitter = JsEmitter::new()
        .for_version(options.angular_version)
        .with_marks(options.sourcemap)
        .with_class_names(map_files.class_names.as_ref());

    // Emit declarations in the order they were pooled: the query predicates
    // (the template pool's first constants), the host bindings' constants,
    // then the template's (constants, child view functions).
    let mut declarations_js = EmittedCode::default();
    let (query_declarations, template_declarations) =
        compiled.declarations.split_at(query_constant_count);
    for decl in
        query_declarations.iter().chain(&host_binding_declarations).chain(template_declarations)
    {
        declarations_js.push_code(&emitter.emit_statement_code(decl));
        declarations_js.push_str("\n");
    }

    // An HMR update replaces the template fields of the live definition, so
    // it takes them from the definition just built: the same text the full
    // transform emits. The host bindings' declarations go along too, as the
    // template may share their constants.
    let hmr_update = hmr_update.is_some().then(|| HmrUpdateParts {
        template_js: cmp_definition_field(&definitions.cmp_definition, "template")
            .map(|template| emitter.emit_expression(template))
            .unwrap_or_default(),
        declarations_js: declarations_js.code.clone(),
        consts_js: cmp_definition_field(&definitions.cmp_definition, "consts")
            .map(|consts| emitter.emit_expression(consts)),
        decls: job.root.decl_count.unwrap_or(0),
        vars: job.root.vars.unwrap_or(0),
        ng_content_selectors_js: cmp_definition_field(
            &definitions.cmp_definition,
            "ngContentSelectors",
        )
        .map(|selectors| emitter.emit_expression(selectors)),
        styles: cmp_definition_styles(&definitions.cmp_definition, &job.pool),
        animations_feature: template_animations_feature,
    });

    // Emit the long styles this component shared (the pool's last constants)
    for decl in &declare_pooled_constants_from(&mut job.pool, template_constant_count) {
        declarations_js.push_code(&emitter.emit_statement_code(decl));
        declarations_js.push_str("\n");
    }
    let inherited_fixups = job.pool.take_inherited_fixups();

    // For HMR, we emit the template separately using compile_template_to_js
    // The ɵcmp already contains the template function inline. Only the HMR
    // `template_updates` map reads it, so skip the second template compile
    // otherwise.
    let template_js = if options.hmr && options.hmr_template_code && hmr_update.is_none() {
        Some(
            // Same Angular version and optional-chaining mode as the ɵcmp, so
            // version-gated emit (such as `--%NS%x` style bindings or `?.`)
            // agrees between the two.
            compile_template_to_js_with_options(
                allocator,
                template,
                metadata.class_name.as_str(),
                file_path,
                &TransformOptions {
                    angular_version: options.angular_version,
                    legacy_optional_chaining: options.legacy_optional_chaining,
                    ..Default::default()
                },
            )
            .map(|output| output.code)
            .map_err(|diags| {
                let mut all_diags = diagnostics.clone();
                all_diags.extend(diags);
                all_diags
            })?,
        )
    } else {
        None
    };
    *shared_pool = job.pool.take_shared();

    // Those of `ɵsetClassMetadata` come once the caller compiled it.
    let hmr_reads = options.hmr.then(|| {
        let mut reads = HmrReads::new(allocator);
        reads.add_definition(&definitions.cmp_definition);
        reads.visit_expression(&definitions.fac_definition);
        reads
    });

    let mut cmp_js = emitter.emit_expression_code(&definitions.cmp_definition);
    let mut fac_js = emitter.emit_expression_code(&definitions.fac_definition);
    let template_positions = if options.sourcemap {
        TemplatePositions::of_component(
            metadata,
            template,
            file_path,
            lines,
            options.root_dirs.as_deref(),
            resolved_resources,
            map_files,
        )
    } else {
        TemplatePositions::Unknown
    };
    for code in [&mut cmp_js, &mut fac_js, &mut declarations_js] {
        code.resolve_positions(|offset| template_positions.get(offset));
    }
    // A later component may share a long style this one has inline; keep the
    // ɵcmp to point it at the constant then.
    let cmp_definition = cmp_definition_has_inline_long_style(&definitions.cmp_definition)
        .then_some(definitions.cmp_definition);

    // Generate class debug info for dev-mode runtime errors
    // This provides class name, file path, and line number for better error messages
    let class_debug_info_js = if !options.advanced_optimizations {
        use crate::class_debug_info::{R3ClassDebugInfo, compile_class_debug_info};
        use crate::output::ast::{OutputExpression, ReadVarExpr};

        // Create component type expression (reference to the class)
        let component_type = OutputExpression::ReadVar(oxc_allocator::Box::new_in(
            ReadVarExpr { name: metadata.class_name.clone(), source_span: None },
            &allocator,
        ));

        // The 1-indexed line of the `class` keyword (ngtsc uses `clazz.name.pos`,
        // which sits right after it), with TypeScript's line-break rules.
        let class_line_number = class_lines.line_at(metadata.class_name_pos as usize);

        // Build the debug info with the actual class declaration line number
        // ngtsc's `extractClassDebugInfo` gives the path relative to the
        // project root, and none for a file outside it. With no root dirs,
        // keep the path as given.
        let debug_file_path = match &options.root_dirs {
            Some(roots) => super::source_locations::project_relative_path(
                file_path,
                roots,
                options.use_case_sensitive_file_names,
            )
            .filter(|path| !path.is_empty()),
            None => Some(file_path.to_string()),
        };
        let mut debug_info = R3ClassDebugInfo::new(component_type, metadata.class_name.clone())
            .with_line_number(class_line_number)
            // ngtsc's ComponentDecoratorHandler passes `forbidOrphanComponents` to
            // `extractClassDebugInfo` for every component, standalone or not.
            .with_forbid_orphan_rendering(options.forbid_orphan_components);
        if let Some(path) = debug_file_path {
            debug_info = debug_info.with_file_path(Ident::from_in(path.as_str(), &allocator));
        }

        // Compile to IIFE-wrapped expression
        let debug_info_expr =
            compile_class_debug_info(allocator, job.core_namespace.as_str(), &debug_info);

        Some(emit_class_expression(&emitter, &debug_info_expr))
    } else {
        None
    };

    // Get the next pool index for the next component in this file
    let next_pool_index = job.pool.next_name_index();

    // Collect any diagnostics from the compilation job
    // (Done after using job to avoid borrow issues).
    // Those of the job that are no errors are not reported.
    diagnostics.extend(job.diagnostics);

    Ok(FullCompilationResult {
        warnings: scope_warnings,
        resolves_at_runtime: options.resolves_scopes() && static_scope.is_none(),
        template_js,
        cmp_js,
        fac_js,
        declarations_js,
        template_positions,
        hmr_reads,
        class_debug_info_js,
        next_pool_index,
        ng_content_selectors,
        has_defer_block,
        implicitly_deferred_imports,
        explicitly_deferred_imports,
        template_style_urls,
        missing_link_urls,
        unprocessed_styles,
        hmr_update,
        cmp_definition,
        inherited_fixups,
    })
}

/// The value of `key` in a `ɵɵdefineComponent({...})` call, to change it.
fn cmp_definition_field_mut<'b, 'a>(
    cmp_definition: &'b mut OutputExpression<'a>,
    key: &str,
) -> Option<&'b mut OutputExpression<'a>> {
    let OutputExpression::InvokeFunction(call) = cmp_definition else { return None };
    let Some(OutputExpression::LiteralMap(config)) = call.args.first_mut() else { return None };
    config
        .entries
        .iter_mut()
        .find(|entry| !entry.is_spread && entry.key.as_str() == key)
        .map(|entry| &mut entry.value)
}

/// The value of `key` in a `ɵɵdefineComponent({...})` call.
fn cmp_definition_field<'b, 'a>(
    cmp_definition: &'b OutputExpression<'a>,
    key: &str,
) -> Option<&'b OutputExpression<'a>> {
    let OutputExpression::InvokeFunction(call) = cmp_definition else { return None };
    let Some(OutputExpression::LiteralMap(config)) = call.args.first() else { return None };
    config
        .entries
        .iter()
        .find(|entry| !entry.is_spread && entry.key.as_str() == key)
        .map(|entry| &entry.value)
}

/// The finished CSS strings in a `ɵɵdefineComponent({...})` call's `styles`
/// (encapsulated and minified as configured, empty ones dropped), reading a
/// shared long style from the component's `pool`.
fn cmp_definition_styles(
    cmp_definition: &OutputExpression<'_>,
    pool: &ConstantPool<'_>,
) -> Vec<String> {
    use crate::output::ast::LiteralValue;
    let Some(OutputExpression::LiteralArray(styles)) =
        cmp_definition_field(cmp_definition, "styles")
    else {
        return Vec::new();
    };
    styles
        .entries
        .iter()
        .filter_map(|style| {
            let style = match style {
                OutputExpression::ReadVar(read) => {
                    match &pool.constants().iter().find(|c| c.name == read.name)?.kind {
                        PooledConstantKind::Literal(literal) => literal.as_ref(),
                        _ => return None,
                    }
                }
                style => style,
            };
            match style {
                OutputExpression::Literal(literal) => match &literal.value {
                    LiteralValue::String(style) => Some(style.to_string()),
                    _ => None,
                },
                _ => None,
            }
        })
        .collect()
}

/// Whether a `ɵɵdefineComponent({...})` call's `styles` hold a string long
/// enough for the constant pool to share inline (its first use in the file).
fn cmp_definition_has_inline_long_style(cmp_definition: &OutputExpression<'_>) -> bool {
    let Some(OutputExpression::LiteralArray(styles)) =
        cmp_definition_field(cmp_definition, "styles")
    else {
        return false;
    };
    styles.entries.iter().any(is_long_string_literal)
}

/// A compiled component whose ɵcmp has a long style inline (see [`apply_inherited_fixups`]).
struct InlineStyleCmp<'a> {
    class_span: Span,
    cmp_definition: OutputExpression<'a>,
    /// The code of the ɵcmp, as it is in the component's `class_definitions` entry.
    cmp_js: EmittedCode,
    template_positions: TemplatePositions,
}

/// Points the earlier component's inline first use of a long style that a
/// later component shared at the shared constant, like the `FixupExpression`
/// ngtsc's single file pool resolves. The constant is declared with the
/// current component's declarations, where ngtsc pools it: all of them go
/// after the imports, before the earlier component.
///
/// `inline_style_cmps` holds the components whose ɵcmp has a long style inline.
fn apply_inherited_fixups<'a>(
    allocator: &'a Allocator,
    emitter: &JsEmitter,
    fixups: Vec<InheritedFixup<'a>>,
    inline_style_cmps: &mut [InlineStyleCmp<'a>],
    class_definitions: &mut HashMap<Span, (EmittedCode, EmittedCode, EmittedCode)>,
    current_declarations_js: &mut EmittedCode,
) {
    for fixup in fixups {
        let declaration =
            emitter.emit_statement_code(&OutputStatement::DeclareVar(oxc_allocator::Box::new_in(
                DeclareVarStmt {
                    name: fixup.name,
                    value: Some(fixup.value.clone_in(allocator)),
                    modifiers: StmtModifier::FINAL,
                    leading_comment: None,
                    source_span: None,
                },
                &allocator,
            )));
        current_declarations_js.push_code(&declaration);
        current_declarations_js.push_str("\n");
        let first_use = inline_style_cmps.iter_mut().find_map(|component| {
            let Some(OutputExpression::LiteralArray(styles)) =
                cmp_definition_field_mut(&mut component.cmp_definition, "styles")
            else {
                return None;
            };
            let style =
                styles.entries.iter_mut().find(|style| style.is_equivalent(&fixup.value))?;
            *style = OutputExpression::ReadVar(oxc_allocator::Box::new_in(
                ReadVarExpr { name: fixup.name, source_span: None },
                &allocator,
            ));
            Some(component)
        });
        let Some(component) = first_use else { continue };
        let Some((property_assignments, ..)) = class_definitions.get_mut(&component.class_span)
        else {
            continue;
        };
        let mut cmp_js = emitter.emit_expression_code(&component.cmp_definition);
        cmp_js.resolve_positions(|offset| component.template_positions.get(offset));
        property_assignments.replace_first(&component.cmp_js, &cmp_js);
        component.cmp_js = cmp_js;
    }
}

/// Resolve template content from inline or external source.
///
/// Precedence matches Angular's AOT compiler (`parseTemplateDeclaration` in
/// `compiler-cli/src/ngtsc/annotations/component/src/resources.ts`): when both
/// `templateUrl` and inline `template` are present, **`templateUrl` wins** and
/// the inline `template` is silently ignored. Angular's reference checks
/// `component.has('templateUrl')` first and returns immediately, so the inline
/// branch is never reached. (ngc's JIT runtime diverges — it prefers inline via
/// `componentNeedsResolution` — but OXC is AOT-equivalent.)
fn resolve_template(
    metadata: &ComponentMetadata<'_>,
    resources: Option<&ResolvedResources>,
) -> (Option<String>, Option<String>) {
    // ngc AOT precedence: templateUrl first. When resources were supplied, a
    // missing entry is reported to the caller instead of falling back to inline.
    if let Some(template_url) = &metadata.template_url {
        if let Some(resources) = resources {
            if let Some(template) = resources.templates.get(template_url.as_str()) {
                // ngc reads the file with TypeScript's `readFile`, which drops a
                // leading BOM. One written in an inline `template` string is text.
                return (Some(strip_bom(template).to_string()), None);
            }
            return (None, Some(template_url.to_string()));
        }
    }

    if let Some(template) = &metadata.template {
        return (Some(template.to_string()), None);
    }

    (None, None)
}

/// A resource file's text as TypeScript's `readFile` gives it to ngc: one leading
/// U+FEFF (byte order mark) dropped.
pub(crate) fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{FEFF}').unwrap_or(text)
}

/// Resolve external styles and put them before the component's own `styles`, as
/// ngtsc does: "external resources (styleUrls) precede inline styles".
///
/// Returns the styleUrls that were NOT found in `resources` (only when
/// resources were provided), so the caller can surface a
/// COMPONENT_RESOURCE_NOT_FOUND diagnostic per missing resource.
fn resolve_styles<'a>(
    allocator: &'a Allocator,
    metadata: &mut ComponentMetadata<'a>,
    resources: Option<&ResolvedResources>,
    path: &str,
    options: &TransformOptions,
) -> Vec<String> {
    use oxc_allocator::FromIn;

    let mut missing = Vec::new();

    if options.external_runtime_styles {
        let urls: std::vec::Vec<_> = metadata.style_urls.iter().copied().collect();
        add_external_styles(allocator, metadata, urls, path, options);
        return missing;
    }

    if let Some(resources) = resources {
        let own = std::mem::replace(&mut metadata.styles, OxcVec::new_in(&allocator));
        // Resolve each styleUrl from the resources
        for style_url in &metadata.style_urls {
            if let Some(style_contents) = resources.styles.get(style_url.as_str()) {
                // Add all resolved style contents to the metadata styles, read like
                // `templateUrl` files: without a leading BOM.
                for style in style_contents {
                    metadata.styles.push(Ident::from_in(strip_bom(style), &allocator));
                }
            } else {
                missing.push(style_url.to_string());
            }
        }
        metadata.url_styles_len = metadata.styles.len();
        metadata.styles.extend(own);
    }

    missing
}

/// Adds the stylesheets `urls` of the component in the file `path` to those the runtime loads
/// (`externalRuntimeStyles`).
fn add_external_styles<'a>(
    allocator: &'a Allocator,
    metadata: &mut ComponentMetadata<'a>,
    urls: impl IntoIterator<Item = Ident<'a>>,
    path: &str,
    options: &TransformOptions,
) {
    let root_dirs = options.root_dirs.as_deref();
    metadata.external_styles.extend(urls.into_iter().map(|url| {
        let file = super::source_locations::resource_path(path, url.as_str(), root_dirs);
        Ident::from(allocator.alloc_str(&file))
    }));
}

/// Compile a component template to JavaScript.
///
/// This is the core template compilation API that can be used
/// when you already have the template source and component name.
///
/// # Arguments
///
/// * `allocator` - Memory allocator
/// * `template` - Template HTML source
/// * `component_name` - Name of the component class
/// * `file_path` - Path to the component file (for error messages)
///
/// # Returns
///
/// A tuple of (template_function, diagnostics) or an error.
pub fn compile_component_template<'a>(
    allocator: &'a Allocator,
    template: &'a str,
    component_name: &str,
    file_path: &str,
) -> Result<(FunctionExpr<'a>, Vec<OxcDiagnostic>), Vec<OxcDiagnostic>> {
    let mut diagnostics = Vec::new();

    // Stage 1: Parse HTML with default options
    // Angular always forces tokenizeExpansionForms: true in parseTemplate()
    let parse_options = ParseTemplateOptions {
        // Enable modern syntax features (block syntax, let declarations)
        enable_block_syntax: true,
        enable_let_syntax: true,
        // Always enable ICU expansion forms - Angular forces this in template.ts:152
        tokenize_expansion_forms: true,
        // preserve_whitespaces defaults to false, matching Angular's default
        ..Default::default()
    };
    let parser = HtmlParser::with_options(allocator, template, file_path, &parse_options);
    let html_result = parser.parse();

    if !html_result.errors.is_empty() {
        // `file_path` names the component's file while error offsets point into
        // the template text — a source label would land in the wrong buffer, so
        // positions stay template-relative (same as `compile_template_for_hmr`
        // and `compile_template_for_linker`).
        let template_origin = TemplateOrigin::Unknown;
        diagnostics.extend(html_parse_error_diagnostics(&html_result.errors, &template_origin));
        return Err(diagnostics);
    }

    // Stage 1.5: Remove whitespace if not preserving (default behavior)
    let untrimmed: &'a [crate::ast::html::HtmlNode<'a>] = allocator.alloc(html_result.nodes);
    let nodes = if parse_options.preserve_whitespaces {
        untrimmed
    } else {
        let processed = remove_whitespaces(allocator, untrimmed, true);
        allocator.alloc(processed) as &_
    };

    // Stage 2: Transform HTML to R3 AST
    let r3_transform_options = R3TransformOptions {
        collect_comment_nodes: parse_options.collect_comment_nodes,
        angular_version: None,
        ..R3TransformOptions::default()
    };
    let transformer = HtmlToR3Transform::new(allocator, template, r3_transform_options)
        .with_untrimmed_nodes(untrimmed);
    let r3_result = transformer.transform(nodes);

    if !r3_result.errors.is_empty() {
        let template_origin = TemplateOrigin::Unknown;
        diagnostics.extend(html_parse_error_diagnostics(&r3_result.errors, &template_origin));
        return Err(diagnostics);
    }

    // Stage 3-5: Ingest and compile
    use oxc_allocator::FromIn;
    let component_name_atom = Ident::from_in(component_name, &allocator);
    let mut job = ingest_component(allocator, component_name_atom, r3_result.nodes);

    let compiled = compile_template(&mut job);

    // Collect any diagnostics from the compilation job
    diagnostics.extend(job.diagnostics.into_iter());

    if !job.emit_errors.is_empty() {
        let template_origin = TemplateOrigin::Unknown;
        diagnostics.extend(emit_error_diagnostics(job.emit_errors, template, &template_origin));
        return Err(diagnostics);
    }

    Ok((compiled.template_fn, diagnostics))
}

/// Compile a template and return JavaScript code.
///
/// This is a convenience function that compiles a template and
/// returns the JavaScript code as a string. Uses default options.
pub fn compile_template_to_js<'a>(
    allocator: &'a Allocator,
    template: &'a str,
    component_name: &str,
    file_path: &str,
) -> Result<String, Vec<OxcDiagnostic>> {
    compile_template_to_js_with_options(
        &allocator,
        template,
        component_name,
        file_path,
        &TransformOptions::default(),
    )
    .map(|output| output.code)
}

/// Compile a template and return JavaScript code with custom options.
///
/// This is a convenience function that compiles a template and
/// returns the JavaScript code, using the provided options.
///
/// When `options.sourcemap` is true, also generates a source map.
pub fn compile_template_to_js_with_options<'a>(
    allocator: &'a Allocator,
    template: &'a str,
    component_name: &str,
    file_path: &str,
    options: &TransformOptions,
) -> Result<TemplateCompileOutput, Vec<OxcDiagnostic>> {
    use crate::pipeline::ingest::{IngestOptions, ingest_component_with_options};
    use oxc_allocator::FromIn;

    let mut diagnostics = Vec::new();

    // Stage 1: Parse HTML with options
    // Angular always forces tokenizeExpansionForms: true in parseTemplate()
    let parse_options = ParseTemplateOptions {
        // Use preserve_whitespaces from options, defaulting to false (Angular's default)
        preserve_whitespaces: options.preserve_whitespaces.unwrap_or(false),
        i18n_normalize_line_endings_in_icus: options.i18n_normalize_line_endings_in_icus,
        // Enable modern syntax features (block syntax, let declarations)
        enable_block_syntax: true,
        enable_let_syntax: true,
        // Always enable ICU expansion forms - Angular forces this in template.ts:152
        tokenize_expansion_forms: true,
        syntax: TemplateSyntax::of(options.angular_version),
        ..Default::default()
    };
    let parser = HtmlParser::with_options(allocator, template, file_path, &parse_options);
    let html_result = parser.parse();

    if !html_result.errors.is_empty() {
        let template_origin = TemplateOrigin::InSource {
            path: file_path,
            source: &LineIndex::of_text(template),
            offset: 0,
            raw_offsets: None,
        };
        diagnostics.extend(html_parse_error_diagnostics(&html_result.errors, &template_origin));
        return Err(diagnostics);
    }

    // Stage 1.5: Remove whitespace if not preserving (default behavior)
    let untrimmed: &'a [crate::ast::html::HtmlNode<'a>] = allocator.alloc(html_result.nodes);
    let nodes = if parse_options.preserve_whitespaces {
        untrimmed
    } else {
        let processed = remove_whitespaces(allocator, untrimmed, true);
        allocator.alloc(processed) as &_
    };

    // Stage 2: Transform HTML to R3 AST
    let r3_transform_options = R3TransformOptions {
        collect_comment_nodes: parse_options.collect_comment_nodes,
        angular_version: options.angular_version,
        enable_i18n_legacy_message_id_format: options.enable_i18n_legacy_message_id_format,
        i18n_trims_message_ids: !options.i18n_preserve_whitespace_for_legacy_extraction,
        i18n_message_spans: options.sourcemap,
    };
    let transformer = HtmlToR3Transform::new(allocator, template, r3_transform_options)
        .with_untrimmed_nodes(untrimmed);
    let r3_result = transformer.transform(nodes);

    if !r3_result.errors.is_empty() {
        let template_origin = TemplateOrigin::InSource {
            path: file_path,
            source: &LineIndex::of_text(template),
            offset: 0,
            raw_offsets: None,
        };
        diagnostics.extend(html_parse_error_diagnostics(&r3_result.errors, &template_origin));
        return Err(diagnostics);
    }

    // Build IngestOptions from TransformOptions
    // OXC is a single-file compiler (local compilation mode): always use Full mode.
    let mode = TemplateCompilationMode::Full;

    let defer_block_deps_emit_mode = if options.jit {
        DeferBlockDepsEmitMode::PerComponent
    } else {
        DeferBlockDepsEmitMode::PerBlock
    };

    // No template path here, so `attachSourceLocations` has nothing to emit.
    let enable_debug_locations = false;

    let ingest_options = IngestOptions {
        mode,
        relative_context_file_path: None,
        i18n_use_external_ids: options.i18n_use_external_ids,
        defer_block_deps_emit_mode,
        relative_template_path: None,
        enable_debug_locations,
        template_source: None,
        mapped_template: options.sourcemap.then_some(template),
        all_deferrable_deps_fn: None,
        defer_blocks: FxHashMap::default(),
        pool_starting_index: 0, // Standalone template compilation starts from 0
        angular_version: options.angular_version,
        legacy_optional_chaining: options.legacy_optional_chaining,
    };

    // Stage 3-5: Ingest and compile
    let component_name_atom = Ident::from_in(component_name, &allocator);
    let mut job = ingest_component_with_options(
        &allocator,
        component_name_atom,
        r3_result.nodes,
        ingest_options,
    );

    // Compile the host bindings before the template, as
    // `compile_component_full` does (Angular's `compileComponentFromMetadata`
    // runs `baseDirectiveFields` first, with one pool): their constants come
    // first, and the template reuses equal ones.
    let mut component_pool = job.pool.take_shared();
    let mut host_output = options.host.as_ref().and_then(|host_input| {
        compile_host_bindings_from_input(
            allocator,
            crate::r3::CORE_ALIAS,
            host_input,
            component_name,
            options.selector.as_deref(),
            job.pool.next_name_index(),
            &mut component_pool,
            options.angular_version,
            options.legacy_optional_chaining,
        )
    });
    job.pool.inherit_shared(component_pool);
    if let Some((host_result, next_pool_index)) = &mut host_output {
        job.pool.continue_from(*next_pool_index);
        job.emit_errors.append(&mut host_result.errors);
    }

    let compiled = compile_template(&mut job);

    // Collect any diagnostics from the compilation job
    diagnostics.extend(job.diagnostics.into_iter());

    if !job.emit_errors.is_empty() {
        let template_origin = TemplateOrigin::InSource {
            path: file_path,
            source: &LineIndex::of_text(template),
            offset: 0,
            raw_offsets: None,
        };
        diagnostics.extend(emit_error_diagnostics(job.emit_errors, template, &template_origin));
        return Err(diagnostics);
    }

    let emitter = JsEmitter::new().for_version(options.angular_version);

    // Build a list of all statements to emit:
    // 1. Declarations (child view functions, pooled constants)
    // 2. Main template function as a declaration
    let mut all_statements: OxcVec<'a, OutputStatement<'a>> = OxcVec::new_in(&allocator);

    // The host bindings' pool declarations (pure functions, etc.) come first,
    // as they were pooled first.
    let mut host_fn = None;
    if let Some((host_result, _)) = host_output {
        all_statements.extend(host_result.declarations);
        host_fn = host_result.host_binding_fn;
    }

    // Add all declarations first (child view functions come before main template)
    for decl in compiled.declarations {
        all_statements.push(decl);
    }

    // Convert the main template function expression to a function declaration
    // The template_fn already has a name set (e.g., "AppComponent_Template")
    if let Some(fn_name) = compiled.template_fn.name.clone() {
        let main_fn_stmt = OutputStatement::DeclareFunction(oxc_allocator::Box::new_in(
            DeclareFunctionStmt {
                name: fn_name,
                params: compiled.template_fn.params,
                statements: compiled.template_fn.statements,
                modifiers: StmtModifier::NONE,
                source_span: compiled.template_fn.source_span,
            },
            &allocator,
        ));
        all_statements.push(main_fn_stmt);
    }

    // Add the host bindings function as a declaration if present
    if let Some(host_fn) = host_fn
        && let Some(fn_name) = host_fn.name
    {
        let host_fn_stmt = OutputStatement::DeclareFunction(oxc_allocator::Box::new_in(
            DeclareFunctionStmt {
                name: fn_name,
                params: host_fn.params,
                statements: host_fn.statements,
                modifiers: StmtModifier::NONE,
                source_span: host_fn.source_span,
            },
            &allocator,
        ));
        all_statements.push(host_fn_stmt);
    }

    // Generate code with optional source map
    if options.sourcemap {
        let code = emitter.with_marks(true).emit_statements_code(&all_statements);
        let (code, map) = code.into_code_and_map(file_path, template, Some(file_path));
        Ok(TemplateCompileOutput::with_source_map(code, map))
    } else {
        let code = emitter.emit_statements(&all_statements);
        Ok(TemplateCompileOutput::new(code))
    }
}

/// Compile a template for HMR, returning both the template function and declarations.
///
/// This is similar to `compile_template_to_js_with_options` but also returns
/// the constant declarations (child view functions, pooled constants) that
/// need to be included in the HMR update module.
pub fn compile_template_for_hmr<'a>(
    allocator: &'a Allocator,
    template: &'a str,
    component_name: &str,
    file_path: &str,
    options: &TransformOptions,
) -> Result<HmrTemplateCompileOutput, Vec<OxcDiagnostic>> {
    use crate::output::ast::OutputExpression;
    use crate::pipeline::ingest::{IngestOptions, ingest_component_with_options};
    use oxc_allocator::{Box, FromIn};

    let mut diagnostics = Vec::new();

    // Stage 1: Parse HTML with options
    let parse_options = ParseTemplateOptions {
        // Use preserve_whitespaces from options, defaulting to false (Angular's default)
        preserve_whitespaces: options.preserve_whitespaces.unwrap_or(false),
        i18n_normalize_line_endings_in_icus: options.i18n_normalize_line_endings_in_icus,
        enable_block_syntax: true,
        enable_let_syntax: true,
        tokenize_expansion_forms: true,
        syntax: TemplateSyntax::of(options.angular_version),
        ..Default::default()
    };
    let parser = HtmlParser::with_options(allocator, template, file_path, &parse_options);
    let html_result = parser.parse();

    if !html_result.errors.is_empty() {
        // `file_path` names the component's file here, while the template text
        // usually came from a `templateUrl` read — so the template has no
        // locatable origin (same as `compile_component_template` /
        // `compile_template_for_linker`) and positions stay template-relative.
        let template_origin = TemplateOrigin::Unknown;
        diagnostics.extend(html_parse_error_diagnostics(&html_result.errors, &template_origin));
        return Err(diagnostics);
    }

    // Stage 1.5: Remove whitespace if not preserving
    let untrimmed: &'a [crate::ast::html::HtmlNode<'a>] = allocator.alloc(html_result.nodes);
    let nodes = if parse_options.preserve_whitespaces {
        untrimmed
    } else {
        let processed = remove_whitespaces(allocator, untrimmed, true);
        allocator.alloc(processed) as &_
    };

    // Stage 2: Transform HTML to R3 AST
    let r3_transform_options = R3TransformOptions {
        collect_comment_nodes: parse_options.collect_comment_nodes,
        angular_version: options.angular_version,
        enable_i18n_legacy_message_id_format: options.enable_i18n_legacy_message_id_format,
        i18n_trims_message_ids: !options.i18n_preserve_whitespace_for_legacy_extraction,
        i18n_message_spans: options.sourcemap,
    };
    let transformer = HtmlToR3Transform::new(allocator, template, r3_transform_options)
        .with_untrimmed_nodes(untrimmed);
    let r3_result = transformer.transform(nodes);

    if !r3_result.errors.is_empty() {
        let template_origin = TemplateOrigin::Unknown;
        diagnostics.extend(html_parse_error_diagnostics(&r3_result.errors, &template_origin));
        return Err(diagnostics);
    }

    let animations_feature = options.angular_version.is_some_and(|v| v.needs_animations_feature())
        && crate::directive::template_uses_animate_leave(&r3_result.nodes);

    // Build IngestOptions from TransformOptions
    // OXC is a single-file compiler (local compilation mode): always use Full mode.
    let mode = TemplateCompilationMode::Full;

    // Defer-block dependency resolution needs component metadata this compile
    // does not have, and PerBlock mode reports "unable to find a dependency
    // function for this deferred block" for every `@defer` when its `blocks`
    // map is not populated — nothing ever populates it here. Local compilation
    // uses PerComponent (upstream handler.ts:1281); with no resolver available
    // it still emits `ɵɵdefer` with a null dependencies argument, which is what
    // PerBlock's empty map would have produced anyway.
    let defer_block_deps_emit_mode = DeferBlockDepsEmitMode::PerComponent;

    // No template path here, so `attachSourceLocations` has nothing to emit.
    let enable_debug_locations = false;

    let ingest_options = IngestOptions {
        mode,
        relative_context_file_path: None,
        i18n_use_external_ids: options.i18n_use_external_ids,
        defer_block_deps_emit_mode,
        relative_template_path: None,
        enable_debug_locations,
        template_source: None,
        mapped_template: options.sourcemap.then_some(template),
        all_deferrable_deps_fn: None,
        defer_blocks: FxHashMap::default(),
        pool_starting_index: 0, // HMR template compilation starts from 0
        angular_version: options.angular_version,
        legacy_optional_chaining: options.legacy_optional_chaining,
    };

    // Stage 3-5: Ingest and compile
    let component_name_atom = Ident::from_in(component_name, &allocator);
    let mut job = ingest_component_with_options(
        &allocator,
        component_name_atom,
        r3_result.nodes,
        ingest_options,
    );

    let compiled = compile_template(&mut job);

    // Collect any diagnostics from the compilation job
    diagnostics.extend(job.diagnostics.into_iter());

    if !job.emit_errors.is_empty() {
        let template_origin = TemplateOrigin::Unknown;
        diagnostics.extend(emit_error_diagnostics(job.emit_errors, template, &template_origin));
        return Err(diagnostics);
    }

    // A pipeline error means the emitted code is already wrong — an update
    // module must not be generated from it, and `decls`/`vars` may not be
    // reliable (they default to 0 when slot allocation never ran, which would
    // size the new TView incorrectly). Non-error diagnostics go out on the
    // output so the caller can surface them.
    if diagnostics.iter().any(|d| d.severity == oxc_diagnostics::Severity::Error) {
        return Err(diagnostics);
    }

    let emitter = JsEmitter::new().for_version(options.angular_version);

    // Emit the template function
    let fn_expr = OutputExpression::Function(Box::new_in(compiled.template_fn, &allocator));
    let template_js = emitter.emit_expression(&fn_expr);

    // Emit the declarations (child view functions, pooled constants)
    let mut declarations_js = String::new();
    for decl in &compiled.declarations {
        let decl_code = emitter.emit_statement(decl);
        declarations_js.push_str(&decl_code);
        declarations_js.push('\n');
    }

    // Extract styles from <style> tags in the template
    let styles: std::vec::Vec<String> = r3_result.styles.iter().map(|s| s.to_string()).collect();
    let style_urls: std::vec::Vec<String> =
        r3_result.style_urls.iter().map(ToString::to_string).collect();

    // Emit the consts array if present
    // The consts array must be included in HMR updates to ensure the template function's
    // constant references match. Without this, the HMR module would spread the old ɵcmp
    // which has a different consts array, causing index out of bounds errors.
    let consts_js = if !job.consts.is_empty() {
        use crate::output::ast::{
            ArrowFunctionBody, ArrowFunctionExpr, LiteralArrayExpr, OutputExpression,
            OutputStatement, ReturnStatement,
        };

        let mut const_entries: OxcVec<'a, OutputExpression<'a>> = OxcVec::new_in(&allocator);
        for const_value in &job.consts {
            const_entries.push(const_value_to_expression(
                allocator,
                job.core_namespace.as_str(),
                const_value,
            ));
        }

        let consts_expr = if !job.consts_initializers.is_empty() {
            // When there are initializers (e.g., i18n variable declarations), wrap consts
            // in an arrow function that runs initializers first and returns the array.
            // This matches what definition.rs does for the initial component definition.
            let mut fn_stmts: OxcVec<'a, OutputStatement<'a>> =
                OxcVec::with_capacity_in(job.consts_initializers.len() + 1, &allocator);

            for stmt in job.consts_initializers.drain(..) {
                fn_stmts.push(stmt);
            }

            fn_stmts.push(OutputStatement::Return(oxc_allocator::Box::new_in(
                ReturnStatement {
                    value: OutputExpression::LiteralArray(oxc_allocator::Box::new_in(
                        LiteralArrayExpr { entries: const_entries, source_span: None },
                        &allocator,
                    )),
                    source_span: None,
                },
                &allocator,
            )));

            OutputExpression::ArrowFunction(oxc_allocator::Box::new_in(
                ArrowFunctionExpr {
                    params: OxcVec::new_in(&allocator),
                    body: ArrowFunctionBody::Statements(fn_stmts),
                    source_span: None,
                },
                &allocator,
            ))
        } else {
            OutputExpression::LiteralArray(oxc_allocator::Box::new_in(
                LiteralArrayExpr { entries: const_entries, source_span: None },
                &allocator,
            ))
        };

        Some(emitter.emit_expression(&consts_expr))
    } else {
        None
    };

    let ng_content_selectors_js =
        job.content_selectors.take().map(|selectors| emitter.emit_expression(&selectors));

    Ok(HmrTemplateCompileOutput {
        template_js,
        declarations_js,
        styles,
        style_urls,
        consts_js,
        decls: job.root.decl_count.unwrap_or(0),
        vars: job.root.vars.unwrap_or(0),
        ng_content_selectors_js,
        animations_feature,
        diagnostics,
    })
}

/// Generate component compilation output for HMR.
///
/// Returns the compiled template and metadata needed for HMR updates.
pub fn compile_for_hmr<'a>(
    allocator: &'a Allocator,
    metadata: &ComponentMetadata<'a>,
    file_path: &str,
) -> Result<(String, String), Vec<OxcDiagnostic>> {
    // Get the template source
    let template = match &metadata.template {
        Some(t) => t.as_str(),
        None => {
            return Err(vec![OxcDiagnostic::error(
                "Component must have an inline template for HMR",
            )]);
        }
    };

    // Compile the template
    let js = compile_template_to_js(allocator, template, &metadata.class_name, file_path)?;

    // Generate the component ID
    let component_id = metadata.component_id(file_path);

    Ok((component_id, js))
}

/// Result of host binding compilation including the next pool index.
struct HostBindingCompilationOutput<'a> {
    /// The compiled host binding result (function, hostAttrs, hostVars).
    result: HostBindingCompilationResult<'a>,
    /// The next constant pool index after host binding compilation.
    /// Used to continue the shared pool state for subsequent compilations.
    next_pool_index: u32,
}

/// Compile host bindings for a component.
///
/// This function converts the raw host binding metadata (strings from the decorator)
/// into a compiled host binding result (function, hostAttrs, hostVars).
///
/// The `pool_starting_index` parameter is used to ensure constant names don't conflict
/// with those already used by the query predicates. In Angular TypeScript, the queries,
/// host bindings and template share the same ConstantPool instance. In our implementation,
/// we pass the component pool's next index and its `shared_pool` to achieve the same effect.
///
/// Returns None if the component has no host bindings.
fn compile_component_host_bindings<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    metadata: &ComponentMetadata<'a>,
    pool_starting_index: u32,
    shared_pool: &mut SharedPool<'a>,
    angular_version: Option<AngularVersion>,
    legacy_optional_chaining: Option<bool>,
) -> Option<HostBindingCompilationOutput<'a>> {
    let host = metadata.host.as_ref()?;

    // Check if there are any host bindings at all
    // Include class_attr and style_attr as they become static attributes
    if host.properties.is_empty()
        && host.attributes.is_empty()
        && host.listeners.is_empty()
        && host.class_attr.is_none()
        && host.style_attr.is_none()
    {
        return None;
    }

    // Get component name and selector
    let component_name = metadata.class_name.clone();
    // Without a selector the bindings are sanitized for any host element. ngtsc
    // did that for `ng-component` alone, which leaves a URL unsanitized on the
    // `<a>` of `createComponent`'s `hostElement`; it has the sanitizer since the
    // releases of `sanitizes_host_bindings_on_concrete_hosts`. The older ones
    // are not copied: they are the ones that security fix is for.
    let component_selector = metadata.selector.clone().unwrap_or_else(|| Ident::from(""));

    // Convert HostMetadata to HostBindingInput
    let input = convert_host_metadata_to_input(
        allocator,
        host,
        component_name,
        component_selector,
        host_bindings_span(metadata.class_name_span),
        TemplateSyntax::of(angular_version),
    );

    // Ingest and compile the host bindings with the pool starting index
    // This ensures constant names continue from where the queries left off
    let mut job = ingest_host_binding_with_version(
        &allocator,
        input,
        pool_starting_index,
        angular_version,
        legacy_optional_chaining,
    );
    job.core_namespace = Ident::from(core_namespace);
    job.pool.inherit_shared(std::mem::take(shared_pool));
    let result = compile_host_bindings(&mut job);
    *shared_pool = job.pool.take_shared();

    // Get the next pool index after host binding compilation
    let next_pool_index = job.pool.next_name_index();

    Some(HostBindingCompilationOutput { result, next_pool_index })
}

/// Convert HostMetadata (raw strings) to HostBindingInput (parsed structures).
///
/// This function parses the host binding expressions from the decorator
/// and creates the properly typed structures needed for ingestion.
///
/// The bindings are at `type_span`, where the component has its name, as in Angular's
/// `createHostBindingsFunction`.
fn convert_host_metadata_to_input<'a>(
    allocator: &'a Allocator,
    host: &HostMetadata<'a>,
    component_name: Ident<'a>,
    component_selector: Ident<'a>,
    type_span: Span,
    syntax: TemplateSyntax,
) -> HostBindingInput<'a> {
    use oxc_allocator::FromIn;

    let binding_parser = BindingParser::with_syntax(allocator, syntax);

    // Convert property bindings: "[class.active]" -> R3BoundAttribute
    let mut properties: OxcVec<'a, R3BoundAttribute<'a>> = OxcVec::new_in(&allocator);

    for (key, value) in host.properties.iter() {
        // Strip the brackets from the key: "[prop]" -> "prop"
        let key_str = key.as_str();
        let prop_name = if key_str.starts_with('[') && key_str.ends_with(']') {
            &key_str[1..key_str.len() - 1]
        } else {
            key_str
        };

        // Determine binding type based on property name prefix
        let (binding_type, final_name, unit) = parse_host_property_name(prop_name);

        // Parse the value expression
        let value_str = allocator.alloc_str(crate::directive::compiler::host_property_expression(
            binding_type,
            value.as_str(),
        ));
        let parse_result = binding_parser.parse_binding(value_str, type_span);

        properties.push(R3BoundAttribute {
            name: Ident::from_in(final_name, &allocator),
            binding_type,
            security_context: SecurityContext::None,
            value: parse_result.ast,
            unit: unit.map(|u| Ident::from_in(u, &allocator)),
            source_span: type_span,
            key_span: type_span,
            value_span: Some(type_span),
            i18n: None,
        });
    }

    // Convert event listeners: "(click)" -> R3BoundEvent
    let mut events: OxcVec<'a, R3BoundEvent<'a>> = OxcVec::new_in(&allocator);

    for (key, value) in host.listeners.iter() {
        // Strip the parentheses from the key: "(click)" -> "click"
        let key_str = key.as_str();
        let event_name = if key_str.starts_with('(') && key_str.ends_with(')') {
            &key_str[1..key_str.len() - 1]
        } else {
            key_str
        };

        let (effective_name, event_type, phase, target) =
            crate::directive::compiler::classify_host_event(event_name);

        // Parse the handler expression
        let value_str = allocator.alloc_str(value.as_str());
        let parse_result = binding_parser.parse_event(value_str, type_span);

        events.push(R3BoundEvent {
            name: Ident::from_in(effective_name, &allocator),
            event_type,
            handler: parse_result.ast,
            target: target.map(|t| Ident::from_in(t, &allocator)),
            phase: phase.map(|p| Ident::from_in(p.as_str(), &allocator)),
            source_span: type_span,
            handler_span: type_span,
            key_span: type_span,
        });
    }

    // Static attributes are already the expressions `hostAttrs` holds, in the
    // order `merge_host_bindings` put them in. The static style and class
    // become string literals, like `o.literal(value)` upstream.
    let literal = |value: &Ident<'a>| {
        crate::output::ast::OutputExpression::Literal(oxc_allocator::Box::new_in(
            crate::output::ast::LiteralExpr {
                value: crate::output::ast::LiteralValue::String(value.clone()),
                source_span: None,
            },
            &allocator,
        ))
    };
    let mut attributes = crate::pipeline::ingest::HostAttributes::default();
    for (key, value) in &host.attributes {
        attributes.insert(*key, value.clone_in(allocator));
    }

    // Like Angular's `createHostBindingsFunction`, a non-empty static style,
    // then class, goes after the other attributes (an empty one is dropped).
    let special = [("style", &host.style_attr), ("class", &host.class_attr)];
    for (name, value) in special {
        if let Some(value) = value.as_ref().filter(|v| !v.is_empty()) {
            attributes.insert(Ident::from(name), literal(value));
        }
    }

    HostBindingInput { component_name, component_selector, properties, attributes, events }
}

/// Convert HostMetadataInput (owned strings) to HostMetadata<'a> (with Atom types).
///
/// This function is used when compiling templates in isolation (e.g., for the compare tool)
/// where the host metadata comes from NAPI options rather than from parsing a decorator.
fn convert_host_metadata_input_to_host_metadata<'a>(
    allocator: &'a Allocator,
    input: &HostMetadataInput,
) -> HostMetadata<'a> {
    use oxc_allocator::FromIn;

    let mut properties: OxcVec<'a, (Ident<'a>, Ident<'a>)> = OxcVec::new_in(&allocator);
    for (k, v) in &input.properties {
        properties
            .push((Ident::from_in(k.as_str(), &allocator), Ident::from_in(v.as_str(), &allocator)));
    }

    let mut attributes: OxcVec<'a, (Ident<'a>, OutputExpression<'a>)> = OxcVec::new_in(&allocator);
    for (k, v) in &input.attributes {
        attributes.push((
            Ident::from_in(k.as_str(), &allocator),
            crate::output::ast::OutputAstBuilder::string(
                allocator,
                Ident::from_in(v.as_str(), &allocator),
            ),
        ));
    }

    let mut listeners: OxcVec<'a, (Ident<'a>, Ident<'a>)> = OxcVec::new_in(&allocator);
    for (k, v) in &input.listeners {
        listeners
            .push((Ident::from_in(k.as_str(), &allocator), Ident::from_in(v.as_str(), &allocator)));
    }

    HostMetadata {
        properties,
        attributes,
        listeners,
        class_attr: input.class_attr.as_ref().map(|s| Ident::from_in(s.as_str(), &allocator)),
        style_attr: input.style_attr.as_ref().map(|s| Ident::from_in(s.as_str(), &allocator)),
    }
}

/// Pool selector attrs constant BEFORE template compilation.
///
/// This matches TypeScript Angular's behavior where the attrs constant is added to
/// the constant pool after the host bindings' constants and BEFORE template ingestion and
/// compilation, ensuring the correct constant ordering in the output. Only Angular
/// before v22.0.0-next.4 emits it (see [`crate::AngularVersion::emits_selector_attrs`]).
///
/// See: packages/compiler/src/render3/view/compiler.ts (v21.2.x)
fn pool_selector_attrs<'a>(
    allocator: &'a Allocator,
    job: &mut crate::pipeline::compilation::ComponentCompilationJob<'a>,
    metadata: &super::metadata::ComponentMetadata<'a>,
) -> Option<crate::output::ast::OutputExpression<'a>> {
    use crate::output::ast::{LiteralArrayExpr, LiteralExpr, LiteralValue, OutputExpression};
    use crate::pipeline::selector::CssSelector;
    use oxc_allocator::FromIn;

    let selector = metadata.selector.as_ref()?;
    let parsed_selectors = CssSelector::parse(selector);
    let first_selector = parsed_selectors.first()?;
    let selector_attrs = first_selector.get_attrs();

    if selector_attrs.is_empty() {
        return None;
    }

    // Build the attrs array: ["attrName", "attrValue", ...]
    let mut attr_entries: OxcVec<'a, OutputExpression<'a>> =
        OxcVec::with_capacity_in(selector_attrs.len(), &allocator);
    for attr in selector_attrs {
        attr_entries.push(OutputExpression::Literal(oxc_allocator::Box::new_in(
            LiteralExpr {
                value: LiteralValue::String(Ident::from_in(attr.as_str(), &allocator)),
                source_span: None,
            },
            &allocator,
        )));
    }

    // Create the attrs array literal
    let attrs_array = OutputExpression::LiteralArray(oxc_allocator::Box::new_in(
        LiteralArrayExpr { entries: attr_entries, source_span: None },
        &allocator,
    ));

    // Pool the attrs array using constantPool.getConstLiteral() with forceShared=true
    // This extracts it to a const like: const _c0 = ["bitBadge", ""];
    Some(job.pool.get_const_literal(attrs_array, true))
}

/// Compile host bindings from HostMetadataInput (owned strings).
///
/// This is used by `compile_template_to_js_with_options` when host metadata is provided
/// via TransformOptions for isolated template compilation, and by the linker.
///
/// Returns a tuple of (result, next_pool_index).
fn compile_host_bindings_from_input<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    host_input: &HostMetadataInput,
    component_name: &str,
    selector: Option<&str>,
    pool_starting_index: u32,
    shared_pool: &mut SharedPool<'a>,
    angular_version: Option<crate::AngularVersion>,
    legacy_optional_chaining: Option<bool>,
) -> Option<(HostBindingCompilationResult<'a>, u32)> {
    use oxc_allocator::FromIn;

    // Check if there are any host bindings at all
    // Include class_attr and style_attr as they become static attributes
    if host_input.properties.is_empty()
        && host_input.attributes.is_empty()
        && host_input.listeners.is_empty()
        && host_input.class_attr.is_none()
        && host_input.style_attr.is_none()
    {
        return None;
    }

    // Convert to HostMetadata
    let host = convert_host_metadata_input_to_host_metadata(allocator, host_input);

    // Get component name and selector as atoms
    let component_name_atom = Ident::from_in(component_name, &allocator);
    // `compile_component_host_bindings` says why it isn't `ng-component`.
    let component_selector =
        selector.map(|s| Ident::from_in(s, &allocator)).unwrap_or_else(|| Ident::from(""));

    // Convert to HostBindingInput and compile
    let input = convert_host_metadata_to_input(
        allocator,
        &host,
        component_name_atom,
        component_selector,
        Span::empty(0),
        TemplateSyntax::of(angular_version),
    );
    let mut job = ingest_host_binding_with_version(
        &allocator,
        input,
        pool_starting_index,
        angular_version,
        legacy_optional_chaining,
    );
    job.core_namespace = Ident::from(core_namespace);
    job.pool.inherit_shared(std::mem::take(shared_pool));
    // Unique in the pool, like the template functions: the linker shares it
    // across the declarations of a scope (Angular's `addNamesToView`)
    let fn_name = format!("{component_name}_{}", job.fn_suffix);
    job.root.fn_name = Some(job.pool.unique_name(&fn_name, false));
    let result = compile_host_bindings(&mut job);
    *shared_pool = job.pool.take_shared();

    Some((result, job.pool.next_name_index()))
}

/// Result of compiling host bindings for the linker.
pub struct LinkerHostBindingOutput {
    /// The host binding function as JS.
    pub fn_js: String,
    /// Number of host variables.
    pub host_vars: u32,
    /// Pool constant declarations (pure functions, etc.) as JS.
    pub declarations_js: String,
    /// The next available pool index after host binding compilation.
    /// Used to continue constant numbering in template compilation.
    pub next_pool_index: u32,
    /// The errors of the bindings. A declaration that has some must not link.
    pub errors: std::vec::Vec<OxcDiagnostic>,
}

/// Compile host bindings for the linker, returning the emitted JS function + hostVars count.
///
/// This takes host property/listener data extracted from a partial declaration and compiles
/// it through the full Angular expression parser and host binding pipeline, producing
/// correctly compiled output (unlike raw string interpolation which would fail for complex
/// Angular template expressions). `shared_pool` carries what the host bindings pool to the
/// component's template (see [`compile_template_for_linker`]), which Angular compiles after
/// them with the same pool.
pub fn compile_host_bindings_for_linker<'a>(
    allocator: &'a Allocator,
    host_input: &HostMetadataInput,
    component_name: &str,
    selector: Option<&str>,
    pool_starting_index: u32,
    shared_pool: &mut SharedPool<'a>,
    core_namespace: &str,
    angular_version: Option<crate::AngularVersion>,
    legacy_optional_chaining: bool,
) -> Option<LinkerHostBindingOutput> {
    let (result, next_pool_index) = compile_host_bindings_from_input(
        allocator,
        allocator.alloc_str(core_namespace),
        host_input,
        component_name,
        selector,
        pool_starting_index,
        shared_pool,
        angular_version,
        // The declaration's, not what the application's version defaults to.
        Some(legacy_optional_chaining),
    )?;

    let emitter = JsEmitter::with_core_namespace(core_namespace);

    let host_vars = result.host_vars.unwrap_or(0);

    // Emit host binding pool declarations (pure functions, etc.)
    let mut declarations_js = String::new();
    for decl in result.declarations.iter() {
        declarations_js.push_str(&emitter.emit_statement(decl));
        declarations_js.push('\n');
    }

    let fn_js = result.host_binding_fn.map(|f| {
        let expr = OutputExpression::Function(oxc_allocator::Box::new_in(f, &allocator));
        emitter.emit_expression(&expr)
    })?;

    let errors = result.errors;
    Some(LinkerHostBindingOutput { fn_js, host_vars, declarations_js, next_pool_index, errors })
}

/// Output from compiling a template for the linker.
///
/// Used by the partial declaration linker to generate `ɵɵdefineComponent` calls
/// from `ɵɵngDeclareComponent` partial declarations.
#[derive(Debug)]
pub struct LinkerTemplateOutput {
    /// The declarations (child view functions, pooled constants) as JavaScript code.
    /// These need to be emitted before the `defineComponent` call.
    pub declarations_js: EmittedCode,

    /// The main template function as a JavaScript expression
    /// (`function ComponentName_Template(rf, ctx) { ... }`).
    pub template_fn_js: EmittedCode,

    /// The next available pool index after template compilation.
    pub next_pool_index: u32,

    /// Number of element/text/container declarations in the root view.
    pub decls: u32,

    /// Number of variable binding slots in the root view.
    pub vars: u32,

    /// The consts array as a JavaScript expression string, if any.
    pub consts_js: Option<EmittedCode>,

    /// The ngContentSelectors array as a JavaScript expression string, if any.
    pub ng_content_selectors_js: Option<String>,

    /// Whether the template needs `ɵɵAnimationsFeature()`: it uses
    /// `animate.leave` and the version is v20.2.0 to v20.3.0. Angular's linker
    /// runs the same `addFeatures` as a full compile.
    pub animations_feature: bool,
}

/// How the linker parses a template, which depends on the version its library was compiled with.
#[derive(Debug, Clone, Copy)]
pub struct LinkerTemplateSyntax<'a> {
    /// The component's `preserveWhitespaces`.
    pub preserve_whitespaces: bool,
    /// Whether `@if (…) {…}` is a block rather than text.
    pub blocks: bool,
    /// Whether `@let x = …;` is a declaration rather than text.
    pub let_declarations: bool,
    /// The component's `interpolation`.
    pub interpolation: Option<InterpolationMarkers<'a>>,
}

/// Compile a template for the linker, returning all data needed to build a `defineComponent` call.
///
/// This is similar to `compile_template_to_js_with_options` but returns a richer result
/// that includes numeric metadata (decls, vars) and the consts/ngContentSelectors as strings,
/// which the linker needs to assemble the `defineComponent({...})` replacement.
///
/// Angular's `compileComponentFromMetadata` compiles the host bindings first, so the
/// template's pool continues from `pool_starting_index` and reuses what the host bindings
/// (and the earlier declarations of the scope) pooled, from `shared_pool` (see
/// [`compile_host_bindings_for_linker`]), which gets what the template pools.
///
/// `template_literal` is the file (as [`LineIndex::of_file`]) and the span of the string in it
/// that `template` is the value of.
///
/// `has_directive_dependencies` is Angular's linker's `!isStandalone` or a directive,
/// component or NgModule dependency. A `@defer` block with a dependency function counts too,
/// and without any the template is compiled in DomOnly mode. `legacy_optional_chaining` is
/// the declaration's `legacyOptionalChaining`. With `sourcemap`, the code has marks for the
/// positions in the file.
pub fn compile_template_for_linker<'a>(
    allocator: &'a Allocator,
    template: &'a str,
    template_literal: (&LineIndex<'_>, Span),
    component_name: &str,
    file_path: &str,
    syntax: &LinkerTemplateSyntax<'a>,
    core_namespace: &str,
    angular_version: Option<crate::AngularVersion>,
    defer_block_deps: &[Option<std::borrow::Cow<'_, str>>],
    has_directive_dependencies: bool,
    legacy_optional_chaining: bool,
    pool_starting_index: u32,
    shared_pool: &mut SharedPool<'a>,
    sourcemap: bool,
) -> Result<LinkerTemplateOutput, std::vec::Vec<OxcDiagnostic>> {
    use crate::pipeline::ingest::{IngestOptions, ingest_component_with_options};
    use oxc_allocator::FromIn;

    let mut diagnostics = std::vec::Vec::new();
    let template_origin = || {
        let (source, Span { start, end, .. }) = template_literal;
        TemplateOrigin::of_literal(template, file_path, source, Span::new(start + 1, end - 1))
    };

    // Stage 1: Parse HTML
    let parse_options = ParseTemplateOptions {
        preserve_whitespaces: syntax.preserve_whitespaces,
        enable_block_syntax: syntax.blocks,
        enable_let_syntax: syntax.let_declarations,
        tokenize_expansion_forms: true,
        syntax: TemplateSyntax::of(angular_version),
        interpolation: syntax.interpolation.map(InterpolationMarkers::to_owned),
        ..Default::default()
    };
    let parser = HtmlParser::with_options(allocator, template, file_path, &parse_options);
    let html_result = parser.parse();

    if !html_result.errors.is_empty() {
        let template_origin = template_origin();
        diagnostics.extend(html_parse_error_diagnostics(&html_result.errors, &template_origin));
        return Err(diagnostics);
    }

    // Stage 1.5: Remove whitespace if not preserving
    let nodes = if parse_options.preserve_whitespaces {
        &html_result.nodes
    } else {
        let processed = remove_whitespaces(allocator, &html_result.nodes, true);
        allocator.alloc(processed) as &_
    };

    // Stage 2: Transform HTML to R3 AST
    let r3_transform_options = R3TransformOptions {
        collect_comment_nodes: parse_options.collect_comment_nodes,
        angular_version,
        i18n_message_spans: sourcemap,
        ..R3TransformOptions::default()
    };
    let transformer = HtmlToR3Transform::new(allocator, template, r3_transform_options)
        .with_interpolation(syntax.interpolation);
    let r3_result = transformer.transform(nodes);

    if !r3_result.errors.is_empty() {
        let template_origin = template_origin();
        diagnostics.extend(html_parse_error_diagnostics(&r3_result.errors, &template_origin));
        return Err(diagnostics);
    }

    let animations_feature = angular_version.is_some_and(|v| v.needs_animations_feature())
        && crate::directive::template_uses_animate_leave(&r3_result.nodes);

    // Like the TS linker's `createR3ComponentDeferMetadata`: the i-th entry of
    // `deferBlockDependencies` belongs to the i-th `@defer` block, and a block
    // past the end of the list (or a `null` entry) has no dependency function.
    let defer_blocks = super::defer_resolver::defer_block_spans(&r3_result.nodes)
        .into_iter()
        .enumerate()
        .map(|(i, span)| {
            let deps_fn = defer_block_deps.get(i).and_then(Option::as_deref).map(|source| {
                OutputExpression::RawSource(oxc_allocator::Box::new_in(
                    RawSourceExpr {
                        source: Ident::from_in(source, &allocator),
                        is_copy: false,
                        source_span: None,
                    },
                    &allocator,
                ))
            });
            (span, deps_fn)
        })
        .collect::<FxHashMap<_, _>>();
    let mode = if has_directive_dependencies
        || defer_blocks.values().any(Option::is_some)
        || angular_version.is_some_and(|v| !v.supports_dom_only_templates())
    {
        TemplateCompilationMode::Full
    } else {
        TemplateCompilationMode::DomOnly
    };

    // Stage 3-5: Ingest and compile
    let ingest_options = IngestOptions {
        mode,
        // Angular's linker names Closure messages after the file it links
        // (`MSG__X_MAIN_JS_0` for `/x/main.js`), never after their ids.
        relative_context_file_path: Some(Ident::from_in(file_path, allocator)),
        i18n_use_external_ids: false,
        defer_block_deps_emit_mode: DeferBlockDepsEmitMode::PerBlock,
        relative_template_path: None,
        enable_debug_locations: false,
        template_source: None,
        mapped_template: sourcemap.then_some(template),
        all_deferrable_deps_fn: None,
        defer_blocks,
        pool_starting_index,
        angular_version,
        // The declaration's, not what the application's version defaults to.
        legacy_optional_chaining: Some(legacy_optional_chaining),
    };

    let component_name_atom = Ident::from_in(component_name, &allocator);
    let mut job = ingest_component_with_options(
        &allocator,
        component_name_atom,
        r3_result.nodes,
        ingest_options,
    );
    job.core_namespace = Ident::from_in(core_namespace, &allocator);
    // The caller drops what a failed template pooled.
    job.pool.inherit_shared(std::mem::take(shared_pool));

    let compiled = compile_template(&mut job);
    *shared_pool = job.pool.take_shared();
    let next_pool_index = job.pool.next_name_index();

    // Collect diagnostics
    diagnostics.extend(job.diagnostics.into_iter());

    if !job.emit_errors.is_empty() {
        let template_origin = template_origin();
        diagnostics.extend(emit_error_diagnostics(job.emit_errors, template, &template_origin));
        return Err(diagnostics);
    }

    // Extract numeric metadata from the compilation job
    let decls = job.root.decl_count.unwrap_or(0);
    let vars = job.root.vars.unwrap_or(0);

    let emitter = JsEmitter::with_core_namespace(core_namespace)
        .for_version(angular_version)
        .with_marks(sourcemap);

    // Emit consts array as JS expression
    let consts_js = if !job.consts.is_empty() {
        let mut const_entries: OxcVec<'a, OutputExpression<'a>> = OxcVec::new_in(&allocator);
        for const_value in &job.consts {
            const_entries.push(const_value_to_expression(
                allocator,
                allocator.alloc_str(core_namespace),
                const_value,
            ));
        }

        let consts_expr = if !job.consts_initializers.is_empty() {
            // Wrap in an arrow function with initializers, as Angular does
            let mut fn_stmts: OxcVec<'a, OutputStatement<'a>> =
                OxcVec::with_capacity_in(job.consts_initializers.len() + 1, &allocator);
            for stmt in job.consts_initializers.drain(..) {
                fn_stmts.push(stmt);
            }
            fn_stmts.push(OutputStatement::Return(oxc_allocator::Box::new_in(
                crate::output::ast::ReturnStatement {
                    value: OutputExpression::LiteralArray(oxc_allocator::Box::new_in(
                        crate::output::ast::LiteralArrayExpr {
                            entries: const_entries,
                            source_span: None,
                        },
                        &allocator,
                    )),
                    source_span: None,
                },
                &allocator,
            )));
            OutputExpression::ArrowFunction(oxc_allocator::Box::new_in(
                ArrowFunctionExpr {
                    params: OxcVec::new_in(&allocator),
                    body: ArrowFunctionBody::Statements(fn_stmts),
                    source_span: None,
                },
                &allocator,
            ))
        } else {
            OutputExpression::LiteralArray(oxc_allocator::Box::new_in(
                crate::output::ast::LiteralArrayExpr { entries: const_entries, source_span: None },
                &allocator,
            ))
        };
        Some(emitter.emit_expression_code(&consts_expr))
    } else {
        None
    };

    // Emit ngContentSelectors as JS expression
    let ng_content_selectors_js =
        job.content_selectors.take().map(|expr| emitter.emit_expression(&expr));

    // The main template function goes inline in the definition, as in Angular's output
    let template_fn_js = emitter.emit_expression_code(&OutputExpression::Function(
        oxc_allocator::Box::new_in(compiled.template_fn, &allocator),
    ));
    let declarations_js = emitter.emit_statements_code(&compiled.declarations);

    let mut output = LinkerTemplateOutput {
        declarations_js,
        template_fn_js,
        next_pool_index,
        decls,
        vars,
        consts_js,
        ng_content_selectors_js,
        animations_feature,
    };
    if sourcemap {
        let positions = TemplatePositions::of_literal(template_origin());
        let codes = [&mut output.declarations_js, &mut output.template_fn_js];
        for code in codes.into_iter().chain(&mut output.consts_js) {
            code.resolve_positions(|offset| positions.get(offset));
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    #[test]
    fn test_transform_angular_file_with_component() {
        let allocator = Allocator::default();
        let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-hello',
    template: '<h1>Hello {{name}}</h1>',
    standalone: true
})
export class HelloComponent {
    name = 'World';
}
"#;

        let result = transform_angular_file(&allocator, "hello.component.ts", source, None, None);

        assert_eq!(result.component_count, 1);
        assert!(!result.has_errors());

        // Check that ɵfac and ɵcmp are injected as external property assignments
        assert!(
            result.code.contains("static ɵfac = "),
            "Code should contain .ɵfac = , but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵcmp ="),
            "Code should contain .ɵcmp =, but got:\n{}",
            result.code
        );
        assert!(result.code.contains("ɵɵdefineComponent"), "Code should contain ɵɵdefineComponent");
    }

    #[test]
    fn test_output_format_matches_angular_convention() {
        // Verify the output format uses static class fields inside the class:
        // 1. Constants/child view functions BEFORE the class
        // 2. Class definition with static ɵfac and ɵcmp fields inside
        // 3. ɵfac comes BEFORE ɵcmp (Angular convention)
        let allocator = Allocator::default();
        let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-test',
    template: '<div>Test</div>'
})
export class TestComponent {}
"#;

        let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

        assert!(!result.has_errors());

        // Verify static fields are inside the class using static class field syntax
        assert!(
            result.code.contains("static ɵfac ="),
            "Should use static class field syntax for ɵfac, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵcmp ="),
            "Should use static class field syntax for ɵcmp, but got:\n{}",
            result.code
        );

        // Verify ɵfac comes before ɵcmp (Angular convention)
        let fac_pos = result.code.find("static ɵfac =").expect("ɵfac should exist");
        let cmp_pos = result.code.find("static ɵcmp =").expect("ɵcmp should exist");
        assert!(
            fac_pos < cmp_pos,
            "ɵfac should come BEFORE ɵcmp (Angular convention). ɵfac at {}, ɵcmp at {}",
            fac_pos,
            cmp_pos
        );

        // Verify it's NOT using external property assignment syntax
        assert!(
            !result.code.contains("TestComponent.ɵfac ="),
            "Should NOT use external property assignment syntax for ɵfac"
        );
        assert!(
            !result.code.contains("TestComponent.ɵcmp ="),
            "Should NOT use external property assignment syntax for ɵcmp"
        );
    }

    #[test]
    fn test_external_declarations_before_class() {
        // Verify that child view functions and constants are placed BEFORE the class
        let allocator = Allocator::default();
        let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-test',
    template: '@for (item of items; track item) { <div>{{item}}</div> }'
})
export class TestComponent {
    items = ['a', 'b'];
}
"#;

        let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

        assert!(!result.has_errors());

        // The @for block should generate a child view function
        let class_pos = result.code.find("class TestComponent").expect("class should exist");

        // Check if there's a child view function (will be named TestComponent_For_N_Template)
        if let Some(child_fn_pos) = result.code.find("function TestComponent_For") {
            assert!(
                child_fn_pos < class_pos,
                "Child view function should come BEFORE the class. Function at {}, class at {}",
                child_fn_pos,
                class_pos
            );
        }
    }

    #[test]
    fn test_transform_file_without_component() {
        let allocator = Allocator::default();
        let source = r#"
export class RegularClass {
    value = 42;
}
"#;

        let result = transform_angular_file(&allocator, "regular.ts", source, None, None);

        assert_eq!(result.component_count, 0);
        assert!(!result.has_errors());
        // Should not have any Angular definitions
        assert!(!result.code.contains("ɵcmp"));
        assert!(!result.code.contains("ɵfac"));
    }

    #[test]
    fn test_transform_with_multiple_components() {
        let allocator = Allocator::default();
        let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-first',
    template: '<div>First</div>'
})
export class FirstComponent {}

@Component({
    selector: 'app-second',
    template: '<div>Second</div>'
})
export class SecondComponent {}
"#;

        let result = transform_angular_file(&allocator, "multi.component.ts", source, None, None);

        assert_eq!(result.component_count, 2);
        assert!(!result.has_errors());
        // With multiple components, each should have ɵcmp property assignment after its class
        // Check that both classes have ɵcmp definitions
        assert!(
            result.code.contains("class FirstComponent") && result.code.contains("static ɵcmp ="),
            "Code should contain FirstComponent with ɵcmp property assignment"
        );
        assert!(
            result.code.contains("class SecondComponent"),
            "Code should contain SecondComponent"
        );
    }

    /// The decorators array inside `ɵsetClassMetadata(...)` on a single line,
    /// for whitespace-insensitive comparison.
    fn set_class_metadata_decorators(code: &str) -> String {
        let start = code.find("ɵsetClassMetadata(").expect("code should contain ɵsetClassMetadata");
        code[start..].split_whitespace().collect()
    }

    #[test]
    fn test_duplicate_component_decorators() {
        // Issue #521: two @Component decorators on one class. ngtsc gives no
        // diagnostic — it compiles the FIRST @Component, leaves the second on
        // the class (downleveled by TS into `__decorate`), and lists BOTH in
        // `setClassMetadata`'s decorators array.
        let allocator = Allocator::default();
        let source = r#"import {Component} from '@angular/core';
@Component({selector: 'a-cmp', template: 'first'})
@Component({selector: 'b-cmp', template: 'second'})
export class C {}
"#;

        let result = transform_angular_file(&allocator, "c.ts", source, None, None);

        assert_eq!(result.component_count, 1);
        assert!(!result.has_errors(), "diagnostics: {:?}", result.diagnostics);

        // The first decorator is compiled: ɵcmp selects 'a-cmp' with the first template.
        assert!(
            result.code.contains("selectors:[[\"a-cmp\"]]"),
            "ɵcmp should compile the first @Component, but got:\n{}",
            result.code
        );

        // The second decorator stays on the emitted class (like ngtsc's
        // __decorate entry for the decorator the compiler did not take).
        assert!(
            result.code.contains("@Component({selector: 'b-cmp', template: 'second'})"),
            "the second @Component should be preserved on the class, but got:\n{}",
            result.code
        );

        // setClassMetadata lists BOTH decorators in source order.
        let metadata = set_class_metadata_decorators(&result.code);
        assert!(
            metadata.contains(
                "ɵsetClassMetadata(C,[{type:Component,args:[{selector:\"a-cmp\",template:\"first\"}]},{type:Component,args:[{selector:\"b-cmp\",template:\"second\"}]}]"
            ),
            "setClassMetadata should list both @Component decorators, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_duplicate_directive_decorators() {
        // Same as the @Component duplicate: ngtsc compiles the first
        // @Directive and lists both in setClassMetadata.
        let allocator = Allocator::default();
        let source = r#"import {Directive} from '@angular/core';
@Directive({selector: '[a-dir]'})
@Directive({selector: '[b-dir]'})
export class D {}
"#;

        let result = transform_angular_file(&allocator, "d.ts", source, None, None);

        assert!(!result.has_errors(), "diagnostics: {:?}", result.diagnostics);
        assert!(
            result.code.contains("selectors:[[\"\",\"a-dir\",\"\"]]"),
            "ɵdir should compile the first @Directive, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("@Directive({selector: '[b-dir]'})"),
            "the second @Directive should be preserved on the class, but got:\n{}",
            result.code
        );
        let metadata = set_class_metadata_decorators(&result.code);
        assert!(
            metadata.contains(
                "[{type:Directive,args:[{selector:\"[a-dir]\"}]},{type:Directive,args:[{selector:\"[b-dir]\"}]}]"
            ),
            "setClassMetadata should list both @Directive decorators, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_duplicate_injectable_decorators() {
        // A standalone @Injectable lists both decorators in setClassMetadata.
        let allocator = Allocator::default();
        let source = r#"import {Injectable} from '@angular/core';
@Injectable({providedIn: 'root'})
@Injectable({providedIn: 'platform'})
export class S {}
"#;

        let result = transform_angular_file(&allocator, "s.ts", source, None, None);

        assert!(!result.has_errors(), "diagnostics: {:?}", result.diagnostics);
        assert!(
            result.code.contains("@Injectable({providedIn: 'platform'})"),
            "the second @Injectable should be preserved on the class, but got:\n{}",
            result.code
        );
        let metadata = set_class_metadata_decorators(&result.code);
        assert!(
            metadata.contains(
                "[{type:Injectable,args:[{providedIn:\"root\"}]},{type:Injectable,args:[{providedIn:\"platform\"}]}]"
            ),
            "setClassMetadata should list both @Injectable decorators, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_co_located_injectable_decorator_in_class_metadata() {
        // ngtsc's `isAngularDecorator` filter admits every decorator imported
        // from `@angular/core`, so a co-located @Injectable is listed in
        // setClassMetadata too (it is also the one removed alongside the
        // compiled @Component's).
        let allocator = Allocator::default();
        let source = r#"import {Component, Injectable} from '@angular/core';
@Component({selector: 'a-cmp', template: 'x'})
@Injectable()
export class C {}
"#;

        let result = transform_angular_file(&allocator, "c.ts", source, None, None);

        assert!(!result.has_errors(), "diagnostics: {:?}", result.diagnostics);
        assert!(
            !result.code.contains("@Injectable"),
            "the @Injectable decorator is compiled into ɵprov and removed, but got:\n{}",
            result.code
        );
        let metadata = set_class_metadata_decorators(&result.code);
        assert!(
            metadata.contains(
                "[{type:Component,args:[{selector:\"a-cmp\",template:\"x\"}]},{type:Injectable}]"
            ),
            "setClassMetadata should list @Component and @Injectable, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_non_angular_decorator_not_in_class_metadata() {
        // A decorator not imported from `@angular/core` is not Angular's:
        // ngtsc's `isAngularDecorator` filter excludes it from setClassMetadata
        // while the decorator itself stays on the emitted class.
        let allocator = Allocator::default();
        let source = r#"import {Component} from '@angular/core';
declare function MyDec(): ClassDecorator;
@Component({selector: 'a-cmp', template: 'x'})
@MyDec()
export class C {}
"#;

        let result = transform_angular_file(&allocator, "c.ts", source, None, None);

        assert!(!result.has_errors(), "diagnostics: {:?}", result.diagnostics);
        assert!(
            result.code.contains("@MyDec()"),
            "the non-Angular decorator should be preserved on the class, but got:\n{}",
            result.code
        );
        let metadata = set_class_metadata_decorators(&result.code);
        assert!(
            !metadata.contains("MyDec"),
            "setClassMetadata should not list a non-Angular decorator, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_transform_with_host_bindings() {
        let allocator = Allocator::default();
        let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-button',
    template: '<ng-content></ng-content>',
    host: {
        '[class.active]': 'isActive',
        '[disabled]': 'isDisabled',
        '(click)': 'onClick()',
        'role': 'button'
    }
})
export class ButtonComponent {
    isActive = false;
    isDisabled = false;
    onClick() {}
}
"#;

        let result = transform_angular_file(&allocator, "button.component.ts", source, None, None);

        assert_eq!(result.component_count, 1);
        assert!(!result.has_errors());
        assert!(
            result.code.contains("static ɵcmp ="),
            "Code should contain .ɵcmp = , but got:\n{}",
            result.code
        );
        // Verify hostBindings is generated (for [class.active], [disabled], (click))
        assert!(result.code.contains("hostBindings"), "Code should contain hostBindings property");
        // Verify hostAttrs is generated for the static 'role' attribute
        assert!(
            result.code.contains("hostAttrs"),
            "Code should contain hostAttrs property for static host attributes, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_transform_with_static_host_attributes_only() {
        // Test that static host attributes (without bindings) generate hostAttrs
        let allocator = Allocator::default();
        let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'bit-error-summary',
    template: '<ng-content></ng-content>',
    host: {
        'aria-live': 'assertive',
        'class': 'tw-block tw-text-danger tw-mt-2'
    }
})
export class BitErrorSummaryComponent {}
"#;

        let result =
            transform_angular_file(&allocator, "error-summary.component.ts", source, None, None);

        assert_eq!(result.component_count, 1);
        assert!(!result.has_errors());
        // Verify hostAttrs is generated for static attributes
        assert!(
            result.code.contains("hostAttrs"),
            "Code should contain hostAttrs property for static host attributes, but got:\n{}",
            result.code
        );
        // Verify the specific attributes are in the output
        assert!(
            result.code.contains("aria-live") || result.code.contains("\"aria-live\""),
            "Code should contain aria-live attribute, but got:\n{}",
            result.code
        );
        // Verify class values are properly split with AttributeMarker.Classes (value 1)
        // Angular expects: hostAttrs: ["aria-live", "assertive", 1, "tw-block", "tw-text-danger", "tw-mt-2"]
        assert!(
            result.code.contains("tw-block") || result.code.contains("\"tw-block\""),
            "Code should contain class name 'tw-block', but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_host_class_attr_generates_classes_marker() {
        // Verify that host: { class: '...' } generates individual class names
        // with the AttributeMarker.Classes marker (value 1)
        let allocator = Allocator::default();
        let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-root',
    template: '<div>Hello</div>',
    host: { class: 'tw-block tw-text-danger' }
})
export class AppComponent {}
"#;

        let result = transform_angular_file(&allocator, "app.component.ts", source, None, None);

        assert_eq!(result.component_count, 1);
        assert!(!result.has_errors());

        // Verify hostAttrs contains the Classes marker (1) followed by individual class names
        // Expected format: hostAttrs: [1, "tw-block", "tw-text-danger"]
        assert!(
            result.code.contains("hostAttrs"),
            "Code should contain hostAttrs, but got:\n{}",
            result.code
        );
        // Check for class names in the output
        assert!(
            result.code.contains("tw-block"),
            "Code should contain class name 'tw-block', but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("tw-text-danger"),
            "Code should contain class name 'tw-text-danger', but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_directive_is_compiled() {
        // This tests the fix for the runtime error:
        // "TypeError: Cannot set property ɵfac of class NavBaseComponent which has only a getter"
        //
        // The issue was that @Directive decorators were only being removed but not compiled,
        // so Angular's JIT runtime would process them and create getter-only ɵfac properties
        // that conflicted with OXC's AOT-compiled ɵfac assignments.
        //
        // The fix is to compile directives properly, generating ɵdir and ɵfac definitions.
        let allocator = Allocator::default();
        let source = r#"
import { Directive } from '@angular/core';

@Directive({
    selector: '[myDirective]'
})
export class MyDirective {}
"#;

        let result = transform_angular_file(&allocator, "my.directive.ts", source, None, None);

        // The @Directive decorator should be removed from the output
        assert!(
            !result.code.contains("@Directive"),
            "Code should NOT contain @Directive decorator, but got:\n{}",
            result.code
        );
        // The class itself should still be present
        assert!(
            result.code.contains("class MyDirective"),
            "Code should still contain the class declaration"
        );
        // ɵdir and ɵfac should be generated
        assert!(
            result.code.contains("static ɵdir = "),
            "Code should contain .ɵdir = , but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵfac = "),
            "Code should contain .ɵfac = , but got:\n{}",
            result.code
        );
        assert!(result.code.contains("ɵɵdefineDirective"), "Code should contain ɵɵdefineDirective");
    }

    #[test]
    fn test_directive_and_component_both_compiled() {
        // Test that both @Component and @Directive classes are properly compiled
        // when they exist in the same file (common inheritance pattern).
        let allocator = Allocator::default();
        let source = r#"
import { Component, Directive } from '@angular/core';

@Directive({
    selector: '[baseNav]'
})
export class NavBaseDirective {}

@Component({
    selector: 'app-nav',
    template: '<div>Nav</div>'
})
export class NavComponent extends NavBaseDirective {}
"#;

        let result = transform_angular_file(&allocator, "nav.component.ts", source, None, None);

        // Both decorators should be removed
        assert!(
            !result.code.contains("@Directive"),
            "Code should NOT contain @Directive decorator"
        );
        assert!(
            !result.code.contains("@Component"),
            "Code should NOT contain @Component decorator"
        );
        // Both classes should still be present
        assert!(result.code.contains("class NavBaseDirective"));
        assert!(result.code.contains("class NavComponent"));
        // Component should have ɵcmp and ɵfac
        assert!(result.code.contains("static ɵcmp ="));
        assert!(result.code.contains("static ɵfac = "));
        // Directive should have ɵdir and ɵfac
        assert!(
            result.code.contains("static ɵdir = "),
            "Code should contain .ɵdir = , but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵfac = "),
            "Code should contain .ɵfac = , but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_abstract_directive_with_empty_parens() {
        // Test @Directive() with empty parentheses (no config object).
        // This is a common pattern for abstract base directive classes.
        // This was the exact case causing the Bitwarden runtime error.
        let allocator = Allocator::default();
        let source = r#"
import { Directive, Output, EventEmitter } from '@angular/core';

@Directive()
export abstract class NavBaseComponent {
    @Output() mainContentClicked: EventEmitter<MouseEvent> = new EventEmitter();
}
"#;

        let result =
            transform_angular_file(&allocator, "nav-base.component.ts", source, None, None);

        // The @Directive() decorator should be removed
        assert!(
            !result.code.contains("@Directive"),
            "Code should NOT contain @Directive decorator, but got:\n{}",
            result.code
        );
        // ɵdir and ɵfac should be generated
        assert!(
            result.code.contains("static ɵdir = "),
            "Code should contain .ɵdir = , but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵfac = "),
            "Code should contain .ɵfac = , but got:\n{}",
            result.code
        );
        // Should have ɵɵdefineDirective call
        assert!(result.code.contains("ɵɵdefineDirective"), "Code should contain ɵɵdefineDirective");
        // Should extract @Output from class members
        assert!(
            result.code.contains("mainContentClicked"),
            "Code should contain mainContentClicked output"
        );
    }

    #[test]
    fn test_injectable_is_compiled() {
        // Test that @Injectable decorated classes are properly compiled
        // with ɵprov definitions generated.
        let allocator = Allocator::default();
        let source = r#"
import { Injectable } from '@angular/core';

@Injectable({
    providedIn: 'root'
})
export class MyService {
    getValue() { return 42; }
}
"#;

        let result = transform_angular_file(&allocator, "my.service.ts", source, None, None);

        // The @Injectable decorator should be removed from the output
        assert!(
            !result.code.contains("@Injectable"),
            "Code should NOT contain @Injectable decorator, but got:\n{}",
            result.code
        );
        // The class itself should still be present
        assert!(
            result.code.contains("class MyService"),
            "Code should still contain the class declaration"
        );
        // ɵprov should be generated
        assert!(
            result.code.contains("static ɵprov = "),
            "Code should contain .ɵprov = , but got:\n{}",
            result.code
        );
        // Should have ɵɵdefineInjectable call
        assert!(
            result.code.contains("ɵɵdefineInjectable"),
            "Code should contain ɵɵdefineInjectable"
        );
        // Should have providedIn: 'root'
        assert!(result.code.contains("root"), "Code should contain providedIn: 'root'");
    }

    #[test]
    fn test_injectable_with_empty_parens() {
        // Test @Injectable() with empty parentheses - should default to providedIn: 'root'.
        let allocator = Allocator::default();
        let source = r#"
import { Injectable } from '@angular/core';

@Injectable()
export class LocalService {}
"#;

        let result = transform_angular_file(&allocator, "local.service.ts", source, None, None);

        // The @Injectable() decorator should be removed
        assert!(
            !result.code.contains("@Injectable"),
            "Code should NOT contain @Injectable decorator, but got:\n{}",
            result.code
        );
        // ɵprov should be generated
        assert!(
            result.code.contains("static ɵprov = "),
            "Code should contain .ɵprov = , but got:\n{}",
            result.code
        );
        // Should have ɵɵdefineInjectable call
        assert!(
            result.code.contains("ɵɵdefineInjectable"),
            "Code should contain ɵɵdefineInjectable"
        );
        // Should NOT have providedIn when not explicitly specified
        assert!(
            !result.code.contains("providedIn"),
            "Code should NOT contain providedIn when not specified, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_injectable_with_use_factory() {
        // Test @Injectable with useFactory provider.
        let allocator = Allocator::default();
        let source = r#"
import { Injectable } from '@angular/core';

@Injectable({
    providedIn: 'root',
    useFactory: () => new MyService('custom')
})
export class MyService {
    constructor(private value: string) {}
}
"#;

        let result = transform_angular_file(&allocator, "factory.service.ts", source, None, None);

        // The @Injectable decorator should be removed
        assert!(
            !result.code.contains("@Injectable"),
            "Code should NOT contain @Injectable decorator, but got:\n{}",
            result.code
        );
        // ɵprov should be generated
        assert!(
            result.code.contains("static ɵprov = "),
            "Code should contain .ɵprov = , but got:\n{}",
            result.code
        );
        // Should have ɵɵdefineInjectable call
        assert!(
            result.code.contains("ɵɵdefineInjectable"),
            "Code should contain ɵɵdefineInjectable"
        );
    }

    #[test]
    fn test_injectable_with_use_value() {
        // Test @Injectable with useValue provider.
        let allocator = Allocator::default();
        let source = r#"
import { Injectable } from '@angular/core';

@Injectable({
    providedIn: 'root',
    useValue: { apiUrl: 'https://api.example.com' }
})
export class Config {}
"#;

        let result = transform_angular_file(&allocator, "config.service.ts", source, None, None);

        // The @Injectable decorator should be removed
        assert!(
            !result.code.contains("@Injectable"),
            "Code should NOT contain @Injectable decorator, but got:\n{}",
            result.code
        );
        // ɵprov should be generated
        assert!(
            result.code.contains("static ɵprov = "),
            "Code should contain .ɵprov = , but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_injectable_and_component_in_same_file() {
        // Test that both @Injectable and @Component are properly compiled
        // when they exist in the same file.
        let allocator = Allocator::default();
        let source = r#"
import { Injectable, Component } from '@angular/core';

@Injectable({
    providedIn: 'root'
})
export class DataService {
    getData() { return [1, 2, 3]; }
}

@Component({
    selector: 'app-data',
    template: '<div>Data</div>'
})
export class DataComponent {
    constructor(private dataService: DataService) {}
}
"#;

        let result = transform_angular_file(&allocator, "data.component.ts", source, None, None);

        // Both decorators should be removed
        assert!(
            !result.code.contains("@Injectable"),
            "Code should NOT contain @Injectable decorator"
        );
        assert!(
            !result.code.contains("@Component"),
            "Code should NOT contain @Component decorator"
        );
        // Injectable should have ɵprov
        assert!(
            result.code.contains("static ɵprov = "),
            "Code should contain .ɵprov = , but got:\n{}",
            result.code
        );
        // Component should have ɵcmp and ɵfac
        assert!(result.code.contains("static ɵcmp ="));
        assert!(result.code.contains("static ɵfac = "));
        // Should have both ɵɵdefineInjectable and ɵɵdefineComponent
        assert!(result.code.contains("ɵɵdefineInjectable"));
        assert!(result.code.contains("ɵɵdefineComponent"));
    }

    #[test]
    fn test_injectable_with_platform_provided_in() {
        // Test @Injectable with providedIn: 'platform'.
        let allocator = Allocator::default();
        let source = r#"
import { Injectable } from '@angular/core';

@Injectable({
    providedIn: 'platform'
})
export class PlatformService {}
"#;

        let result = transform_angular_file(&allocator, "platform.service.ts", source, None, None);

        // ɵprov should be generated
        assert!(
            result.code.contains("static ɵprov = "),
            "Code should contain .ɵprov = , but got:\n{}",
            result.code
        );
        // Should have providedIn: 'platform'
        assert!(result.code.contains("platform"), "Code should contain providedIn: 'platform'");
    }

    #[test]
    fn test_pipe_is_compiled() {
        // Test that @Pipe decorated classes are properly compiled
        // with ɵpipe definitions generated.
        let allocator = Allocator::default();
        let source = r#"
import { Pipe, PipeTransform } from '@angular/core';

@Pipe({
    name: 'uppercase'
})
export class UppercasePipe implements PipeTransform {
    transform(value: string): string {
        return value.toUpperCase();
    }
}
"#;

        let result = transform_angular_file(&allocator, "uppercase.pipe.ts", source, None, None);

        // The @Pipe decorator should be removed from the output
        assert!(
            !result.code.contains("@Pipe"),
            "Code should NOT contain @Pipe decorator, but got:\n{}",
            result.code
        );
        // The class itself should still be present
        assert!(
            result.code.contains("class UppercasePipe"),
            "Code should still contain the class declaration"
        );
        // ɵpipe should be generated
        assert!(
            result.code.contains("static ɵpipe = "),
            "Code should contain .ɵpipe = , but got:\n{}",
            result.code
        );
        // ɵfac should be generated for dependency injection
        assert!(
            result.code.contains("static ɵfac = "),
            "Code should contain static {{ this.ɵfac = for DI, but got:\n{}",
            result.code
        );
        // Should have ɵɵdefinePipe call
        assert!(result.code.contains("ɵɵdefinePipe"), "Code should contain ɵɵdefinePipe");
        // Should contain the pipe name
        assert!(result.code.contains("uppercase"), "Code should contain pipe name 'uppercase'");
    }

    #[test]
    fn test_pipe_pure_true() {
        // Test @Pipe with pure: true (default behavior).
        let allocator = Allocator::default();
        let source = r#"
import { Pipe } from '@angular/core';

@Pipe({
    name: 'myPure',
    pure: true
})
export class MyPurePipe {}
"#;

        let result = transform_angular_file(&allocator, "my-pure.pipe.ts", source, None, None);

        assert!(
            result.code.contains("static ɵpipe = "),
            "Code should contain .ɵpipe = , but got:\n{}",
            result.code
        );
        // pure: true should be in output
        assert!(result.code.contains("pure"), "Code should contain 'pure' property");
    }

    #[test]
    fn test_pipe_pure_false() {
        // Test @Pipe with pure: false (impure pipe).
        let allocator = Allocator::default();
        let source = r#"
import { Pipe } from '@angular/core';

@Pipe({
    name: 'impure',
    pure: false
})
export class ImpurePipe {}
"#;

        let result = transform_angular_file(&allocator, "impure.pipe.ts", source, None, None);

        assert!(
            result.code.contains("static ɵpipe = "),
            "Code should contain .ɵpipe = , but got:\n{}",
            result.code
        );
        // pure: false should be in output
        assert!(
            result.code.contains("false"),
            "Code should contain 'false' for pure: false, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_pipe_standalone_false() {
        // Test @Pipe with standalone: false (non-standalone pipe for v18 compatibility).
        let allocator = Allocator::default();
        let source = r#"
import { Pipe } from '@angular/core';

@Pipe({
    name: 'legacy',
    standalone: false
})
export class LegacyPipe {}
"#;

        let result = transform_angular_file(&allocator, "legacy.pipe.ts", source, None, None);

        assert!(
            result.code.contains("static ɵpipe = "),
            "Code should contain .ɵpipe = , but got:\n{}",
            result.code
        );
        // standalone: false should be in output
        assert!(
            result.code.contains("standalone"),
            "Code should contain 'standalone' property when false, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_pipe_and_component_in_same_file() {
        // Test that both @Pipe and @Component are properly compiled
        // when they exist in the same file.
        let allocator = Allocator::default();
        let source = r#"
import { Pipe, Component } from '@angular/core';

@Pipe({
    name: 'format'
})
export class FormatPipe {}

@Component({
    selector: 'app-data',
    template: '<div>{{ value | format }}</div>'
})
export class DataComponent {
    value = 'test';
}
"#;

        let result = transform_angular_file(&allocator, "data.component.ts", source, None, None);

        // Both decorators should be removed
        assert!(!result.code.contains("@Pipe"), "Code should NOT contain @Pipe decorator");
        assert!(
            !result.code.contains("@Component"),
            "Code should NOT contain @Component decorator"
        );
        // Pipe should have ɵpipe and ɵfac
        assert!(
            result.code.contains("static ɵpipe = "),
            "Code should contain .ɵpipe = , but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵfac = "),
            "Code should contain static {{ this.ɵfac = for DI, but got:\n{}",
            result.code
        );
        // Component should have ɵcmp and ɵfac
        assert!(result.code.contains("static ɵcmp ="));
        assert!(result.code.contains("static ɵfac = "));
        // Should have both ɵɵdefinePipe and ɵɵdefineComponent
        assert!(result.code.contains("ɵɵdefinePipe"));
        assert!(result.code.contains("ɵɵdefineComponent"));
    }

    #[test]
    fn test_all_decorators_in_same_file() {
        // Test that @Component, @Directive, @Injectable, and @Pipe are all
        // properly compiled when they exist in the same file.
        let allocator = Allocator::default();
        let source = r#"
import { Component, Directive, Injectable, Pipe } from '@angular/core';

@Pipe({
    name: 'myPipe'
})
export class MyPipe {}

@Injectable({
    providedIn: 'root'
})
export class MyService {}

@Directive({
    selector: '[myDirective]'
})
export class MyDirective {}

@Component({
    selector: 'app-root',
    template: '<div myDirective>{{ value | myPipe }}</div>'
})
export class AppComponent {
    value = 'test';
}
"#;

        let result = transform_angular_file(&allocator, "app.component.ts", source, None, None);

        // All decorators should be removed
        assert!(!result.code.contains("@Pipe"), "Code should NOT contain @Pipe decorator");
        assert!(
            !result.code.contains("@Injectable"),
            "Code should NOT contain @Injectable decorator"
        );
        assert!(
            !result.code.contains("@Directive"),
            "Code should NOT contain @Directive decorator"
        );
        assert!(
            !result.code.contains("@Component"),
            "Code should NOT contain @Component decorator"
        );

        // All definitions should be generated
        assert!(
            result.code.contains("static ɵpipe = "),
            "Code should contain .ɵpipe = , but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵprov = "),
            "Code should contain .ɵprov = , but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵdir = "),
            "Code should contain .ɵdir = , but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵfac = "),
            "Code should contain .ɵfac = , but got:\n{}",
            result.code
        );
        assert!(result.code.contains("static ɵcmp ="));
        assert!(result.code.contains("static ɵfac = "));

        // Should have all define functions
        assert!(result.code.contains("ɵɵdefinePipe"));
        assert!(result.code.contains("ɵɵdefineInjectable"));
        assert!(result.code.contains("ɵɵdefineDirective"));
        assert!(result.code.contains("ɵɵdefineComponent"));
    }

    #[test]
    fn test_ng_module_is_compiled() {
        // Test that @NgModule decorated classes are properly compiled
        // with ɵmod definitions generated.
        let allocator = Allocator::default();
        let source = r#"
import { NgModule } from '@angular/core';

@NgModule({
    declarations: [AppComponent],
    imports: [CommonModule],
    exports: [AppComponent],
    bootstrap: [AppComponent]
})
export class AppModule {}
"#;

        let result = transform_angular_file(&allocator, "app.module.ts", source, None, None);

        // The @NgModule decorator should be removed from the output
        assert!(
            !result.code.contains("@NgModule"),
            "Code should NOT contain @NgModule decorator, but got:\n{}",
            result.code
        );
        // The class itself should still be present
        assert!(
            result.code.contains("class AppModule"),
            "Code should still contain the class declaration"
        );
        // ɵmod should be generated
        assert!(
            result.code.contains("static ɵmod = "),
            "Code should contain .ɵmod = , but got:\n{}",
            result.code
        );
        // Should have ɵɵdefineNgModule call
        assert!(result.code.contains("ɵɵdefineNgModule"), "Code should contain ɵɵdefineNgModule");
        // Should have declarations, imports, exports, bootstrap
        assert!(result.code.contains("declarations"), "Code should contain declarations");
        assert!(result.code.contains("imports"), "Code should contain imports");
        assert!(result.code.contains("exports"), "Code should contain exports");
        assert!(result.code.contains("bootstrap"), "Code should contain bootstrap");
    }

    #[test]
    fn test_ng_module_empty_decorator() {
        // Test @NgModule({}) with empty config object.
        let allocator = Allocator::default();
        let source = r#"
import { NgModule } from '@angular/core';

@NgModule({})
export class EmptyModule {}
"#;

        let result = transform_angular_file(&allocator, "empty.module.ts", source, None, None);

        // The @NgModule() decorator should be removed
        assert!(
            !result.code.contains("@NgModule"),
            "Code should NOT contain @NgModule decorator, but got:\n{}",
            result.code
        );
        // ɵmod should be generated
        assert!(
            result.code.contains("static ɵmod = "),
            "Code should contain .ɵmod = , but got:\n{}",
            result.code
        );
        // Should have ɵɵdefineNgModule call
        assert!(result.code.contains("ɵɵdefineNgModule"), "Code should contain ɵɵdefineNgModule");
    }

    #[test]
    fn test_ng_module_with_schemas() {
        // Test @NgModule with schemas for custom elements.
        let allocator = Allocator::default();
        let source = r#"
import { NgModule, CUSTOM_ELEMENTS_SCHEMA } from '@angular/core';

@NgModule({
    schemas: [CUSTOM_ELEMENTS_SCHEMA]
})
export class CustomElementsModule {}
"#;

        let result =
            transform_angular_file(&allocator, "custom-elements.module.ts", source, None, None);

        // ɵmod should be generated without schemas: like ngtsc, they are only
        // kept in the class metadata.
        let mod_line = result.code.lines().find(|l| l.contains("static ɵmod = ")).unwrap();
        assert!(!mod_line.contains("schemas"), "ɵmod should not list schemas: {mod_line}");
        assert!(
            result.code.contains("schemas:[CUSTOM_ELEMENTS_SCHEMA]"),
            "Class metadata should keep schemas, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_ng_module_with_id() {
        // Test @NgModule with module ID for registration.
        let allocator = Allocator::default();
        let source = r#"
import { NgModule } from '@angular/core';

@NgModule({
    id: 'unique-module-id'
})
export class IdentifiedModule {}
"#;

        let result = transform_angular_file(&allocator, "identified.module.ts", source, None, None);

        // ɵmod should be generated
        assert!(
            result.code.contains("static ɵmod = "),
            "Code should contain .ɵmod = , but got:\n{}",
            result.code
        );
        // Should contain the module id
        assert!(
            result.code.contains("unique-module-id"),
            "Code should contain the module id, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_ng_module_and_component_in_same_file() {
        // Test that both @NgModule and @Component are properly compiled
        // when they exist in the same file.
        let allocator = Allocator::default();
        let source = r#"
import { NgModule, Component } from '@angular/core';

@Component({
    selector: 'app-root',
    template: '<div>Hello</div>',
    standalone: false
})
export class AppComponent {}

@NgModule({
    declarations: [AppComponent],
    bootstrap: [AppComponent]
})
export class AppModule {}
"#;

        let result = transform_angular_file(&allocator, "app.module.ts", source, None, None);

        // Both decorators should be removed
        assert!(!result.code.contains("@NgModule"), "Code should NOT contain @NgModule decorator");
        assert!(
            !result.code.contains("@Component"),
            "Code should NOT contain @Component decorator"
        );
        // NgModule should have ɵmod
        assert!(
            result.code.contains("static ɵmod = "),
            "Code should contain .ɵmod = , but got:\n{}",
            result.code
        );
        // Component should have ɵcmp and ɵfac
        assert!(result.code.contains("static ɵcmp ="));
        assert!(result.code.contains("static ɵfac = "));
        // Should have both ɵɵdefineNgModule and ɵɵdefineComponent
        assert!(result.code.contains("ɵɵdefineNgModule"));
        assert!(result.code.contains("ɵɵdefineComponent"));
    }

    #[test]
    fn test_all_decorators_including_ng_module() {
        // Test that @Component, @Directive, @Injectable, @Pipe, and @NgModule
        // are all properly compiled when they exist in the same file.
        let allocator = Allocator::default();
        let source = r#"
import { Component, Directive, Injectable, Pipe, NgModule } from '@angular/core';

@Pipe({ name: 'myPipe', standalone: false })
export class MyPipe {}

@Injectable({ providedIn: 'root' })
export class MyService {}

@Directive({ selector: '[myDirective]', standalone: false })
export class MyDirective {}

@Component({
    selector: 'app-root',
    template: '<div myDirective>{{ value | myPipe }}</div>',
    standalone: false
})
export class AppComponent {
    value = 'test';
}

@NgModule({
    declarations: [AppComponent, MyDirective, MyPipe],
    providers: [MyService],
    bootstrap: [AppComponent]
})
export class AppModule {}
"#;

        let result = transform_angular_file(&allocator, "app.module.ts", source, None, None);

        // All decorators should be removed
        assert!(!result.code.contains("@Pipe"), "Code should NOT contain @Pipe decorator");
        assert!(
            !result.code.contains("@Injectable"),
            "Code should NOT contain @Injectable decorator"
        );
        assert!(
            !result.code.contains("@Directive"),
            "Code should NOT contain @Directive decorator"
        );
        assert!(
            !result.code.contains("@Component"),
            "Code should NOT contain @Component decorator"
        );
        assert!(!result.code.contains("@NgModule"), "Code should NOT contain @NgModule decorator");

        // All definitions should be generated
        assert!(
            result.code.contains("static ɵpipe = "),
            "Code should contain .ɵpipe = , but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵprov = "),
            "Code should contain .ɵprov = , but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵdir = "),
            "Code should contain .ɵdir = , but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵfac = "),
            "Code should contain .ɵfac = , but got:\n{}",
            result.code
        );
        assert!(result.code.contains("static ɵcmp ="));
        assert!(result.code.contains("static ɵfac = "));
        assert!(
            result.code.contains("static ɵmod = "),
            "Code should contain .ɵmod = , but got:\n{}",
            result.code
        );

        // Should have all define functions
        assert!(result.code.contains("ɵɵdefinePipe"));
        assert!(result.code.contains("ɵɵdefineInjectable"));
        assert!(result.code.contains("ɵɵdefineDirective"));
        assert!(result.code.contains("ɵɵdefineComponent"));
        assert!(result.code.contains("ɵɵdefineNgModule"));
    }

    #[test]
    fn test_ng_module_with_forward_refs() {
        // Test @NgModule with forwardRef for circular dependencies.
        let allocator = Allocator::default();
        let source = r#"
import { NgModule, forwardRef } from '@angular/core';

@NgModule({
    declarations: [forwardRef(() => MyComponent)]
})
export class AppModule {}
"#;

        let result =
            transform_angular_file(&allocator, "forward-ref.module.ts", source, None, None);

        // ɵmod should be generated
        assert!(
            result.code.contains("static ɵmod = "),
            "Code should contain .ɵmod = , but got:\n{}",
            result.code
        );
        // Should have ɵɵdefineNgModule call
        assert!(result.code.contains("ɵɵdefineNgModule"), "Code should contain ɵɵdefineNgModule");
        // When forward refs are detected, arrays may be wrapped in functions
        assert!(result.code.contains("declarations"), "Code should contain declarations");
    }

    #[test]
    fn test_build_import_map_with_resolved_imports() {
        // Test that resolved_imports overrides barrel export paths
        let allocator = Allocator::default();
        let source_type = SourceType::tsx();
        let code = r#"
            import { AriaDisableDirective } from '../a11y';
            import { OtherDirective } from './other';
        "#;
        let parser_ret = Parser::new(&allocator, code, source_type).parse();

        // Without resolved imports, source modules come from the import declaration
        let import_map_without_resolved =
            build_import_map(&allocator, &parser_ret.program.body, None);
        assert_eq!(
            import_map_without_resolved
                .get(&Ident::from("AriaDisableDirective"))
                .map(|i| i.source_module.as_str()),
            Some("../a11y")
        );

        // With resolved imports, source modules are overridden
        let mut resolved_imports = HashMap::new();
        resolved_imports.insert(
            "AriaDisableDirective".to_string(),
            "../a11y/aria-disable.directive".to_string(),
        );

        let import_map_with_resolved =
            build_import_map(&allocator, &parser_ret.program.body, Some(&resolved_imports));

        // AriaDisableDirective should have the resolved path
        assert_eq!(
            import_map_with_resolved
                .get(&Ident::from("AriaDisableDirective"))
                .map(|i| i.source_module.as_str()),
            Some("../a11y/aria-disable.directive"),
            "AriaDisableDirective should use resolved path"
        );

        // OtherDirective should still use the original import path (not in resolved_imports)
        assert_eq!(
            import_map_with_resolved
                .get(&Ident::from("OtherDirective"))
                .map(|i| i.source_module.as_str()),
            Some("./other"),
            "OtherDirective should use original import path"
        );
    }

    #[test]
    fn test_has_word_like_alias() {
        for source in
            ["i0", "(i12)", "x.i0_1;", "{ 'i1': 1 }", "i0\u{a0}= 1", "\u{a0}i0", r"\u0069 = 1"]
        {
            assert!(has_word_like_alias(source), "{source}");
        }
        for source in ["", "i", "i18n", "i18nService", "i0a", "i0_a", "$i0", "mini0", "i0$", "x1"] {
            assert!(!has_word_like_alias(source), "{source}");
        }
    }

    #[test]
    fn test_resolved_imports_in_transform_options() {
        // Test that resolved_imports in TransformOptions is used for host directive resolution,
        // where the class is read through a generated import: before 22.3.2.
        let allocator = Allocator::default();
        let source = r#"
import { Component } from '@angular/core';
import { AriaDisableDirective } from '../a11y';

@Component({
    selector: 'app-test',
    template: '<div>Test</div>',
    hostDirectives: [AriaDisableDirective]
})
export class TestComponent {}
"#;

        let mut resolved_imports = HashMap::new();
        resolved_imports.insert(
            "AriaDisableDirective".to_string(),
            "../a11y/aria-disable.directive".to_string(),
        );

        let options = TransformOptions {
            resolved_imports: Some(resolved_imports),
            angular_version: Some(AngularVersion::new(22, 3, 0)),
            ..TransformOptions::default()
        };

        let result =
            transform_angular_file(&allocator, "test.component.ts", source, Some(&options), None);

        assert!(!result.has_errors());
        // The output should contain the host directive feature
        assert!(
            result.code.contains("HostDirectivesFeature"),
            "Code should contain HostDirectivesFeature, but got:\n{}",
            result.code
        );

        // The output should contain an import statement for the resolved path
        // (../a11y/aria-disable.directive), NOT the barrel path (../a11y)
        assert!(
            result.code.contains("'../a11y/aria-disable.directive'"),
            "Code should import from resolved path '../a11y/aria-disable.directive', but got:\n{}",
            result.code
        );

        // The output should NOT contain an import for just the barrel path
        // (unless it's also used for another purpose)
        // Note: The barrel path might still appear in the original import at the top,
        // but the namespace import should use the resolved path
        assert!(
            !result.code.contains("import * as i1 from '../a11y'"),
            "Code should NOT have namespace import from barrel path '../a11y', but got:\n{}",
            result.code
        );
    }

    #[cfg(feature = "cross_file_elision")]
    #[test]
    fn test_cross_file_elision_resolves_host_directive_barrel() {
        use std::fs;
        use tempfile::TempDir;

        // Create a temp directory structure similar to bitwarden:
        // a11y/
        //   aria-disable.directive.ts
        //   index.ts  (re-exports AriaDisableDirective)
        // button/
        //   button.component.ts (imports AriaDisableDirective from '../a11y')

        let dir = TempDir::new().unwrap();

        // Create a11y/aria-disable.directive.ts
        fs::create_dir_all(dir.path().join("a11y")).unwrap();
        fs::write(
            dir.path().join("a11y/aria-disable.directive.ts"),
            r#"
import { Directive } from '@angular/core';

@Directive({
    selector: '[ariaDisable]'
})
export class AriaDisableDirective {}
"#,
        )
        .unwrap();

        // Create a11y/index.ts (barrel export)
        fs::write(
            dir.path().join("a11y/index.ts"),
            "export { AriaDisableDirective } from './aria-disable.directive';\n",
        )
        .unwrap();

        // Create button/button.component.ts
        fs::create_dir_all(dir.path().join("button")).unwrap();
        let component_source = r#"
import { Component } from '@angular/core';
import { AriaDisableDirective } from '../a11y';

@Component({
    selector: 'app-button',
    template: '<button>Click me</button>',
    hostDirectives: [AriaDisableDirective]
})
export class ButtonComponent {}
"#;
        let component_path = dir.path().join("button/button.component.ts");
        fs::write(&component_path, component_source).unwrap();

        let allocator = Allocator::default();
        let mut options = TransformOptions::default();
        options.cross_file_elision = true;
        options.base_dir = Some(dir.path().to_path_buf());

        let result = transform_angular_file(
            &allocator,
            component_path.to_str().unwrap(),
            component_source,
            Some(&options),
            None,
        );

        assert!(!result.has_errors(), "Transform should not have errors: {:?}", result.diagnostics);

        // The output should contain the host directive feature
        assert!(
            result.code.contains("HostDirectivesFeature"),
            "Code should contain HostDirectivesFeature, but got:\n{}",
            result.code
        );

        // The output should use the ORIGINAL import path (barrel path), matching Angular's behavior.
        // Angular's compiler uses original import paths, not barrel-resolved paths.
        assert!(
            result.code.contains("'../a11y'"),
            "Code should import from original barrel path '../a11y', but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_inject_decorator_with_different_type_module_generates_namespace_import() {
        // When @Inject(TOKEN) is used and the type annotation comes from a different module
        // than the token, setClassMetadata should emit a namespace-prefixed type reference
        // and generate the namespace import for the type's module.
        //
        // Example: @Inject(DARK_THEME) darkTheme$: Observable<boolean>
        //   - Token: DARK_THEME from '@app/theme'
        //   - Type: Observable from 'rxjs'
        //   - Expected: { type: i2.Observable, decorators: [{ type: Inject, args: [DARK_THEME] }] }
        //   - Expected import: import * as i2 from "rxjs"
        let allocator = Allocator::default();
        let source = r#"
import { Component, Inject } from '@angular/core';
import { Observable } from 'rxjs';
import { DARK_THEME } from '@app/theme';

@Component({
    selector: 'app-test',
    template: '<div></div>'
})
export class TestComponent {
    constructor(
        @Inject(DARK_THEME) protected readonly darkTheme$: Observable<boolean>,
    ) {}
}
"#;

        let mut options = TransformOptions::default();
        options.emit_class_metadata = true;

        let result =
            transform_angular_file(&allocator, "test.component.ts", source, Some(&options), None);

        // Like ngtsc, the factory names @Inject(DARK_THEME) as written, so only
        // rxjs gets a namespace import (i1 for Observable).
        assert!(
            result.code.contains("import * as i1 from 'rxjs'"),
            "Should generate namespace import for rxjs, but got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("import * as i2"),
            "@app/theme should not get a namespace import, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("import { DARK_THEME } from '@app/theme'"),
            "The DARK_THEME import should be kept, but got:\n{}",
            result.code
        );

        // The factory should use DARK_THEME as written
        assert!(
            result.code.contains("ɵɵdirectiveInject(DARK_THEME)"),
            "Factory should use DARK_THEME as written, but got:\n{}",
            result.code
        );

        // The setClassMetadata ctor params should reference i1.Observable
        assert!(
            result.code.contains("i1.Observable"),
            "setClassMetadata should use namespace-prefixed Observable, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_inject_decorator_with_service_type_from_different_module() {
        // Similar to the Observable case but with a service type:
        // @Inject(TOKEN) service: AbstractService
        // where TOKEN is from one module and AbstractService is from another.
        let allocator = Allocator::default();
        let source = r#"
import { Component, Inject } from '@angular/core';
import { AbstractService, SERVICE_TOKEN } from './service';
import { Store } from '@ngrx/store';

@Component({
    selector: 'app-test',
    template: '<div></div>'
})
export class TestComponent {
    constructor(
        @Inject(SERVICE_TOKEN) private readonly service: AbstractService,
        private readonly store: Store,
    ) {}
}
"#;

        let mut options = TransformOptions::default();
        options.emit_class_metadata = true;

        let result =
            transform_angular_file(&allocator, "test.component.ts", source, Some(&options), None);

        // The type 'AbstractService' is imported from './service' and should get a namespace import
        // even though the @Inject token 'SERVICE_TOKEN' is also from './service'.
        // The factory generates i1 for @ngrx/store (Store), so ./service should get i2
        // for the metadata type reference.
        assert!(
            result.code.contains("i1.Store") || result.code.contains("i2.Store"),
            "Should generate namespace-prefixed Store reference, but got:\n{}",
            result.code
        );

        // AbstractService should get a namespace-prefixed reference in metadata
        // (the exact index depends on registration order, but it must be namespace-prefixed)
        assert!(
            result.code.contains("i1.AbstractService")
                || result.code.contains("i2.AbstractService"),
            "setClassMetadata should use namespace-prefixed AbstractService, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_inject_decorator_with_type_only_import_skips_namespace() {
        // When the type annotation is from a type-only import (`import type { X }`),
        // setClassMetadata should NOT generate a namespace import for it because
        // type-only imports are erased at runtime and don't resolve to values.
        // Angular's compiler uses typeToValue() which returns null for interfaces/types.
        let allocator = Allocator::default();
        let source = r#"
import { Component, Inject, InjectionToken } from '@angular/core';
import type { SomeInterface } from './some.interface';

const MY_TOKEN = new InjectionToken<SomeInterface>('my-token');

@Component({
    selector: 'app-test',
    template: '<div></div>'
})
export class TestComponent {
    constructor(
        @Inject(MY_TOKEN) private readonly data: SomeInterface,
    ) {}
}
"#;

        let mut options = TransformOptions::default();
        options.emit_class_metadata = true;

        let result =
            transform_angular_file(&allocator, "test.component.ts", source, Some(&options), None);

        // Should NOT generate a namespace import for ./some.interface
        // (the original `import type` statement may still appear, but no `import * as iN`)
        assert!(
            !result.code.contains("import * as i1 from './some.interface'"),
            "Should NOT generate namespace import for type-only import, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_inject_decorator_with_inline_type_specifier_skips_namespace() {
        // Same as above but with inline type specifier: `import { type X } from '...'`
        let allocator = Allocator::default();
        let source = r#"
import { Component, Inject, InjectionToken } from '@angular/core';
import { type SomeInterface } from './some.interface';

const MY_TOKEN = new InjectionToken<SomeInterface>('my-token');

@Component({
    selector: 'app-test',
    template: '<div></div>'
})
export class TestComponent {
    constructor(
        @Inject(MY_TOKEN) private readonly data: SomeInterface,
    ) {}
}
"#;

        let mut options = TransformOptions::default();
        options.emit_class_metadata = true;

        let result =
            transform_angular_file(&allocator, "test.component.ts", source, Some(&options), None);

        // Should NOT generate a namespace import for ./some.interface
        assert!(
            !result.code.contains("import * as i1 from './some.interface'"),
            "Should NOT generate namespace import for inline type-only import, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_aliased_import_di_token_uses_exported_name_in_factory_and_ctor_params() {
        // Aliased DI token: factory inject and ctorParameters both use the export
        // name (`i1.ExportedName`), never the local alias.
        let allocator = Allocator::default();
        let source = r#"
import { Component } from '@angular/core';
import { ExportedName as LocalAlias } from './svc';

@Component({
    selector: 'app-x',
    template: '',
    standalone: true,
})
export class X {
    constructor(x: LocalAlias) {}
}
"#;

        let mut options = TransformOptions::default();
        options.emit_class_metadata = true;

        let result =
            transform_angular_file(&allocator, "x.component.ts", source, Some(&options), None);

        assert!(!result.has_errors(), "Transform should not have errors: {:?}", result.diagnostics);

        // Namespace import for the service module
        assert!(
            result.code.contains("import * as i1 from './svc'"),
            "Should generate namespace import for './svc', but got:\n{}",
            result.code
        );

        // Factory inject AND setClassMetadata ctorParameters must use the export name
        assert!(
            result.code.contains("i1.ExportedName"),
            "Factory and/or ctorParameters should use i1.ExportedName, but got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("i1.LocalAlias"),
            "Must not emit i1.LocalAlias (undefined on namespace); got:\n{}",
            result.code
        );

        // setClassMetadata ctorParameters type field specifically
        let ctor_params_ok = result.code.contains("type: i1.ExportedName")
            || result.code.contains("type:i1.ExportedName");
        assert!(
            ctor_params_ok,
            "setClassMetadata ctorParameters should use type: i1.ExportedName, but got:\n{}",
            result.code
        );
    }

    /// Path rewrite keeps the specifier export name: `Foo as Bar` + resolve to
    /// `./pkg` still emits `i1.Foo` (target exports `Foo`, not `Bar`).
    #[test]
    fn test_resolved_imports_path_only_keeps_export_name() {
        use std::collections::HashMap;

        let allocator = Allocator::default();
        let source = r#"
import { Component } from '@angular/core';
import { Foo as Bar } from '@pkg';

@Component({
    selector: 'app-x',
    template: '',
    standalone: true,
})
export class X {
    constructor(x: Bar) {}
}
"#;

        let mut resolved = HashMap::new();
        resolved.insert("Bar".to_string(), "./pkg".to_string());

        let mut options = TransformOptions::default();
        options.emit_class_metadata = true;
        options.resolved_imports = Some(resolved);

        let result =
            transform_angular_file(&allocator, "x.component.ts", source, Some(&options), None);

        assert!(!result.has_errors(), "errors: {:?}", result.diagnostics);
        assert!(
            result.code.contains("import * as i1 from './pkg'"),
            "namespace import should use resolved path; got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("i1.Foo"),
            "should keep export name Foo after path rewrite; got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("i1.Bar"),
            "must not use local alias Bar on namespace; got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_directive_factory_deps_get_correct_namespace_resolution() {
        // Regression test for bug where resolve_factory_dep_namespaces() was NOT called
        // for @Directive constructor deps. This caused bare ReadVar references (e.g., Store)
        // to remain unresolved, resulting in incorrect namespace prefixes at runtime
        // (e.g., i0.Store instead of the correct i1.Store).
        //
        // The fix: Added resolve_factory_dep_namespaces() call for directive deps in
        // the directive processing path of transform_angular_file().
        let allocator = Allocator::default();
        let source = r#"
import { Directive } from '@angular/core';
import { Store } from '@ngrx/store';
import { SomeService } from '@app/services';

@Directive({ selector: '[myDir]' })
export class MyDirective {
    constructor(private store: Store, private svc: SomeService) {}
}
"#;

        let result = transform_angular_file(&allocator, "my.directive.ts", source, None, None);

        assert!(!result.has_errors(), "Transform should not have errors: {:?}", result.diagnostics);

        // Verify namespace imports are generated for the external modules
        assert!(
            result.code.contains("import * as i1 from '@ngrx/store'"),
            "Should generate namespace import for @ngrx/store, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("import * as i2 from '@app/services'"),
            "Should generate namespace import for @app/services, but got:\n{}",
            result.code
        );

        // Verify the factory uses the correct namespace prefixes for deps
        // Store should be i1.Store (from @ngrx/store), NOT i0.Store
        assert!(
            result.code.contains("i1.Store"),
            "Factory should reference Store as i1.Store (from @ngrx/store), but got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("i0.Store"),
            "Factory should NOT reference Store as i0.Store (that's @angular/core), but got:\n{}",
            result.code
        );

        // SomeService should be i2.SomeService (from @app/services), NOT i0.SomeService
        assert!(
            result.code.contains("i2.SomeService"),
            "Factory should reference SomeService as i2.SomeService (from @app/services), but got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("i0.SomeService"),
            "Factory should NOT reference SomeService as i0.SomeService (that's @angular/core), but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_pipe_and_injectable_on_same_class() {
        // Test that @Pipe + @Injectable on the same class both get compiled.
        // Issue: https://github.com/voidzero-dev/oxc-angular-compiler/issues/65
        let allocator = Allocator::default();
        let source = r#"
import { Pipe, Injectable, PipeTransform } from '@angular/core';

@Pipe({ name: 'osTypeIcon' })
@Injectable({ providedIn: 'root' })
export class OSTypeIconPipe implements PipeTransform {
  transform(os: string): string {
    return os;
  }
}
"#;

        let result = transform_angular_file(&allocator, "os-type-icon.pipe.ts", source, None, None);

        // Both decorators should be removed
        assert!(
            !result.code.contains("@Pipe"),
            "Code should NOT contain @Pipe decorator, but got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("@Injectable"),
            "Code should NOT contain @Injectable decorator, but got:\n{}",
            result.code
        );

        // Both definitions should be generated
        assert!(
            result.code.contains("static ɵpipe = "),
            "Code should contain ɵpipe definition, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵprov = "),
            "Code should contain ɵprov definition, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵfac = "),
            "Code should contain ɵfac definition, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_injectable_and_pipe_reversed_order() {
        // Test that @Injectable + @Pipe (reversed order) on the same class both get compiled.
        let allocator = Allocator::default();
        let source = r#"
import { Pipe, Injectable, PipeTransform } from '@angular/core';

@Injectable({ providedIn: 'root' })
@Pipe({ name: 'osTypeIcon' })
export class OSTypeIconPipe implements PipeTransform {
  transform(os: string): string {
    return os;
  }
}
"#;

        let result = transform_angular_file(&allocator, "os-type-icon.pipe.ts", source, None, None);

        // Both decorators should be removed
        assert!(
            !result.code.contains("@Pipe"),
            "Code should NOT contain @Pipe decorator, but got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("@Injectable"),
            "Code should NOT contain @Injectable decorator, but got:\n{}",
            result.code
        );

        // Both definitions should be generated
        assert!(
            result.code.contains("static ɵpipe = "),
            "Code should contain ɵpipe definition, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵprov = "),
            "Code should contain ɵprov definition, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵfac = "),
            "Code should contain ɵfac definition, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_component_and_injectable_on_same_class() {
        // Test that @Component + @Injectable on the same class both get compiled.
        // Angular allows this: @Component is PRIMARY, @Injectable is SHARED.
        let allocator = Allocator::default();
        let source = r#"
import { Component, Injectable } from '@angular/core';

@Component({
  selector: 'test-cmp',
  template: '<div>test</div>'
})
@Injectable()
export class TestCmp {}
"#;

        let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

        assert!(
            !result.code.contains("@Component"),
            "Code should NOT contain @Component decorator, but got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("@Injectable"),
            "Code should NOT contain @Injectable decorator, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵcmp = "),
            "Code should contain ɵcmp definition, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵprov = "),
            "Code should contain ɵprov definition, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵfac = "),
            "Code should contain ɵfac definition, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_directive_and_injectable_on_same_class() {
        // Test that @Directive + @Injectable on the same class both get compiled.
        // Angular allows this: @Directive is PRIMARY, @Injectable is SHARED.
        let allocator = Allocator::default();
        let source = r#"
import { Directive, Injectable } from '@angular/core';

@Directive({
  selector: '[testDir]'
})
@Injectable()
export class TestDir {}
"#;

        let result = transform_angular_file(&allocator, "test.directive.ts", source, None, None);

        assert!(
            !result.code.contains("@Directive"),
            "Code should NOT contain @Directive decorator, but got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("@Injectable"),
            "Code should NOT contain @Injectable decorator, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵdir = "),
            "Code should contain ɵdir definition, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵprov = "),
            "Code should contain ɵprov definition, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵfac = "),
            "Code should contain ɵfac definition, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_ng_module_and_injectable_on_same_class() {
        // Test that @NgModule + @Injectable on the same class both get compiled.
        // Angular allows this: @NgModule is PRIMARY, @Injectable is SHARED.
        let allocator = Allocator::default();
        let source = r#"
import { NgModule, Injectable } from '@angular/core';

@NgModule({})
@Injectable()
export class TestNgModule {}
"#;

        let result = transform_angular_file(&allocator, "test.module.ts", source, None, None);

        assert!(
            !result.code.contains("@NgModule"),
            "Code should NOT contain @NgModule decorator, but got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("@Injectable"),
            "Code should NOT contain @Injectable decorator, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵmod = "),
            "Code should contain ɵmod definition, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵprov = "),
            "Code should contain ɵprov definition, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵfac = "),
            "Code should contain ɵfac definition, but got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("static ɵinj = "),
            "Code should contain ɵinj definition, but got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_directive_host_directives_get_namespace_resolution() {
        // Regression test for https://github.com/voidzero-dev/oxc-angular-compiler/issues/68
        // hostDirectives references must use namespace-prefixed references (e.g., i1.BrnTooltipTrigger)
        // instead of bare variable references (e.g., BrnTooltipTrigger), because the original
        // named import may be elided and replaced by a namespace import. Since 22.3.2 ngtsc keeps
        // the named import and reads the class through it.
        let allocator = Allocator::default();
        let options = TransformOptions {
            angular_version: Some(AngularVersion::new(22, 3, 0)),
            ..TransformOptions::default()
        };
        let source = r#"
import { Directive } from '@angular/core';
import { BrnTooltipTrigger } from '@spartan-ng/brain/tooltip';

@Directive({
    selector: '[uTooltip]',
    hostDirectives: [{ directive: BrnTooltipTrigger }]
})
export class UnityTooltipTrigger {}
"#;

        let result = transform_angular_file(
            &allocator,
            "tooltip.directive.ts",
            source,
            Some(&options),
            None,
        );

        assert!(!result.has_errors(), "Transform should not have errors: {:?}", result.diagnostics);

        // Verify namespace import is generated for the external module
        assert!(
            result.code.contains("import * as i1 from '@spartan-ng/brain/tooltip'"),
            "Should generate namespace import for @spartan-ng/brain/tooltip, but got:\n{}",
            result.code
        );

        // Verify the host directive uses the namespace-prefixed reference
        assert!(
            result.code.contains("i1.BrnTooltipTrigger"),
            "Host directive should reference BrnTooltipTrigger as i1.BrnTooltipTrigger, but got:\n{}",
            result.code
        );

        // Verify there's no bare BrnTooltipTrigger reference in the features array
        // (it should only appear in the import statement and as i1.BrnTooltipTrigger)
        let features_section = result.code.split("features:").nth(1);
        if let Some(features) = features_section {
            assert!(
                !features.contains("BrnTooltipTrigger")
                    || features.contains("i1.BrnTooltipTrigger"),
                "Features should NOT contain bare BrnTooltipTrigger reference, but got:\n{}",
                result.code
            );
        }
    }
}
