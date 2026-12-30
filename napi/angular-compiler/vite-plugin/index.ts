/**
 * Oxc Angular Vite Plugin
 *
 * A simplified Vite plugin for Angular that uses Oxc's Rust-based compiler.
 * This plugin handles:
 * - Template compilation
 * - Style processing
 * - Hot Module Replacement (HMR)
 */

import { existsSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { readFile, writeFile } from 'node:fs/promises'
import { ServerResponse } from 'node:http'
import { createRequire } from 'node:module'
import { basename, dirname, isAbsolute, join, posix, relative, resolve, sep } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

import { createDebug } from 'obug'
import type {
  Connect,
  DevEnvironment,
  EnvironmentModuleNode,
  ErrorPayload,
  HmrContext,
  ModuleNode,
  Plugin,
  ResolvedConfig,
  Rolldown,
  ViteDevServer,
} from 'vite'
import { preprocessCSS, normalizePath } from 'vite'

// Debug loggers - enable with DEBUG=vite:oxc-angular:*
const debugHmr = createDebug('vite:oxc-angular:hmr')
const debugTransform = createDebug('vite:oxc-angular:transform')

import {
  transformAngularFile,
  extractComponentUrls,
  compileComponentHmrUpdate,
  componentHmrFingerprint,
  minifyComponentStyle,
  ModuleCache,
  type InlineStyle,
  type ProcessedStyle,
  type TransformOptions,
  type ResolvedResources,
  type AngularVersion,
  type TransformResult,
  type OxcError,
} from '#binding'

import { asyncDownlevelPlugin, usesZoneJs } from './angular-async-downlevel-plugin.js'
import { bootstrapPlugin } from './angular-bootstrap-plugin.js'
import { buildOptimizerPlugin } from './angular-build-optimizer-plugin.js'
import { cspNoncePlugin } from './angular-csp-nonce-plugin.js'
import { fileReplacementsPlugin } from './angular-file-replacements-plugin.js'
import { JIT_STYLE_REGEX, jitCompilerPlugin, jitPlugin } from './angular-jit-plugin.js'
import { lazyRoutesPlugin } from './angular-lazy-routes-plugin.js'
import { angularLinkerPlugin } from './angular-linker-plugin.js'
import {
  mayHaveDecorator,
  NativeDecorators,
  nativeDecoratorsPlugin,
} from './angular-native-decorators-plugin.js'
import { hasVitestPlugin, serverEnvironmentPlugin } from './angular-server-plugin.js'
import { createStampFile, ssrManifestPlugin } from './angular-ssr-manifest-plugin.js'
import { styleAssetsPlugin } from './angular-style-assets-plugin.js'
import { typeCheckPlugin } from './angular-type-check-plugin.js'
import {
  angularOptionErrors,
  deepReexportsWarning,
  outputOptions,
  tsconfigOutputOptions,
} from './utils/angular-options.js'
import { installedAngularVersion } from './utils/angular-version.js'
import { isFileSystemCaseSensitive, pathKey } from './utils/case-sensitive.js'
import { lightningCssOptions, styleTargets } from './utils/css-target.js'
import {
  combineErrors,
  overlayError,
  reportedDiagnostic,
  reportedWarning,
  type ReportedError,
} from './utils/diagnostic.js'
import {
  dtsMapSource,
  dtsSourceCandidates,
  findDtsFiles,
  injectDtsDeclarationsWithIdentityMap,
  injectDtsFile,
  isDtsFile,
  isProjectTsSource,
  matchDtsSources,
  realPathOrSelf,
  type DtsClassDeclaration,
} from './utils/dts.js'
import { FileChanges, type MissedEvents } from './utils/file-changes.js'
import { FileNames } from './utils/file-names.js'
import { identitySourceMap, prependJitCompilerImport } from './utils/jit-compiler-import.js'
import { readPackageJson } from './utils/package-json.js'
import { pluginsPerBuild } from './utils/plugins-per-build.js'
import { readModifiedFile } from './utils/read-file.js'
import { isOfOtherVite, RolldownStyles } from './utils/rolldown-styles.js'
import { RootNames } from './utils/root-names.js'
import { SharedRuns } from './utils/shared-runs.js'
import { readsSourcemap } from './utils/sourcemap.js'
import { styleError } from './utils/style-error.js'
import { renewStyleImports } from './utils/style-imports.js'
import {
  devUrl,
  IMPORTED,
  INLINED,
  isPublicFile,
  rebaseImportedUrls,
  StyleAssets,
} from './utils/style-urls.js'
import {
  appProject,
  readAngularCompilerOptions,
  readTsconfigState,
  type TsconfigState,
} from './utils/tsconfig.js'

/**
 * Plugin options for the Angular Vite plugin.
 */
export interface PluginOptions {
  /**
   * Path to the app's tsconfig, relative to the working directory. Vite strips
   * TypeScript with its compiler options (Vite's `tsconfig`, unless the config
   * sets one), so `useDefineForClassFields: false` there lowers class fields as
   * `tsc` does.
   *
   * The compiler reads values from other files (decorator metadata, `const
   * enum` members, base classes) through the tsconfig's `paths`, `baseUrl`
   * and `customConditions`, from the project that includes the file when the
   * tsconfig only lists `references` (as the `tsconfig.json` of `ng new`).
   * Without this option it uses Vite's `tsconfig`, else the `tsconfig.json`
   * in Vite's root when there is one. Only this option changes Vite's own
   * `tsconfig`; the fallbacks leave it as it is. It also turns on Vite's
   * `resolve.tsconfigPaths`, unless the config sets that: without it, the dev
   * server and Vitest do not find what the app imports through the `paths`. Not
   * if an entry of `paths` names a declaration file (`./types/lib.d.ts`): Vite
   * would load that as the module.
   *
   * Its `angularCompilerOptions`, with those of the configs it `extends`, are
   * used as by `ngc` and `ng build`. The options below that have the same name
   * win over them, with a warning when the two differ. `compilationMode` is not
   * read from there. Nor are the options of the projects that a tsconfig only
   * `references`.
   */
  tsconfig?: string

  /**
   * Report type errors, those of templates too, as `oxc-ngc` does for the files of the `tsconfig`
   * and what they import. Default: `false`. If the `tsconfig` has no files and only `references`,
   * as the `tsconfig.json` of `ng new`, the check is for the `tsconfig.app.json` among them.
   *
   * In dev, they are in the terminal and in an overlay. Neither the page nor HMR waits for the
   * check, so the page runs the new code in spite of errors. The first check starts when the first
   * page has loaded. Vite's `server.hmr.overlay: false` turns off this overlay and that of Vite.
   *
   * In a build, an error fails it before Vite empties the output directory, and a warning does not.
   * tsdown has emptied it before the build starts, so without Vite, a build that watches prints the
   * errors and writes the output.
   *
   * There is no check in Vitest and `vite preview`. For builds only, use the `command` that Vite
   * gives to the function in the config: `typeCheck: command === 'build'`.
   */
  typeCheck?: boolean

  /**
   * Workspace root directory. Default: the working directory, or the `cwd` of a
   * build without Vite (plain Rolldown, tsdown), where it also stands for Vite's
   * root.
   */
  workspaceRoot?: string

  /**
   * The language of inline styles, as a file extension (`scss`, ...): of a
   * component's `styles` and of `<style>` elements in its inline `template`.
   * Default: `css`. The Angular CLI's `inlineStyleLanguage`.
   */
  inlineStylesExtension?: string

  /**
   * Enable JIT compilation mode: components are compiled at run time by
   * `@angular/compiler`, which the app must then have installed.
   *
   * Like the Angular CLI with `aot: false` (it puts the compiler first in the
   * browser and server polyfills), the compiler runs before any app code: each
   * app module the plugin transforms (TypeScript outside `node_modules`,
   * decorated or not) starts with an import of a module that imports the
   * compiler, resolved from Vite's `root`. Libraries that are not linked
   * (`linkerExclude`) then find it when their `ɵɵngDeclare*` calls run. Not in
   * `compilationMode: 'partial'`, whose output must not depend on the compiler.
   */
  jit?: boolean

  /** Enable live reload / HMR. */
  liveReload?: boolean

  /** Enable source map generation. */
  sourceMap?: boolean | { scripts?: boolean; vendor?: boolean }

  /**
   * Whether the app runs without zone.js.
   *
   * Unless it is zoneless, `async`/`await`, async generators and `for await` in
   * application code and its dependencies are downleveled to generators, as the
   * Angular CLI does, so zone.js can track them (`fakeAsync`/`tick()`, change
   * detection after an `await`, and what a page of the server waits for).
   *
   * Default: zoneless unless `zone.js` is installed in a `node_modules` above the
   * Vite root.
   */
  zoneless?: boolean

  /**
   * Minify final component styles before emitting them into `styles: [...]`.
   *
   * When set to `"auto"` or left undefined, this follows Vite's resolved CSS
   * minification settings for production builds:
   *
   * - `true`: always minify component styles
   * - `false`: never minify component styles
   * - `"auto"`/`undefined`: use `build.cssMinify` when set, otherwise fall back
   *   to `build.minify`
   *
   * In dev, `"auto"` defaults to `false`. Without Vite (plain Rolldown, tsdown),
   * it minifies the styles of a library, as ng-packagr does, and else follows
   * `output.minify`.
   */
  minifyComponentStyles?: boolean | 'auto'

  /**
   * File replacements (for environment files), as in `angular.json`. Paths are relative to
   * `workspaceRoot`. Every module that resolves to `replace` resolves to `with` instead, decorated
   * or not.
   *
   * Not applied in builds that emit declarations (tsdown `dts`, rolldown-plugin-dts,
   * vite-plugin-dts), where the `.d.ts` files could not follow the replacements: JS and types both
   * come from the original files, with a warning. The Angular CLI has no `fileReplacements` for
   * libraries either.
   *
   * The compiler follows them too when it reads values from other files: a decorator value imported
   * from a replaced file (for example `template: environment.TEMPLATE`, or a `templateUrl`) and
   * `const enum` types come from the replacement. One level only, as in the Angular CLI: a
   * replacement is not replaced again.
   */
  fileReplacements?: Array<{ replace: string; with: string }>

  /** Path to main.server.ts for SSR manifest generation. Auto-detected from src/main.server.ts if not specified. */
  ssrEntry?: string

  /**
   * Give `@angular/ssr` the client CSS in the SSR manifest, so it inlines the critical CSS of each
   * server-rendered page and loads the stylesheets without blocking rendering, like the Angular
   * CLI's `optimization.styles.inlineCritical` (default: true, as in its production builds).
   *
   * For `@angular/ssr` 22.2+, the manifest has the critical CSS plans of the `beasties` that
   * `@angular/ssr` depends on, and the page's `ngCspNonce` as `nonce`; before 22.2, the CSS files
   * as server assets. `index.csr.html` gets its critical CSS when the server is built.
   *
   * As with the CLI, the critical CSS is an inline `<style>`, and the stylesheets load with an inline
   * script (22.2+) or, before 22.2, inline `onload` handlers (a script with the nonce when the
   * page has `ngCspNonce`). Under a CSP that blocks
   * inline scripts and styles, put `ngCspNonce` on the app root (22.2+: the plugin passes the nonce
   * of the built `index.html` as `nonce`; before 22.2, `@angular/ssr` reads it from each rendered
   * page), or set this to `false`; otherwise the stylesheets stay `media="print"`.
   *
   * An app without a server gets it only with `true`: a build then inlines the critical CSS of its
   * HTML pages, for which the project needs the package `beasties`.
   */
  inlineCriticalCss?: boolean

  /**
   * How a build with a server treats the routes of the app's server routes (`ServerRoute[]`), as
   * the Angular CLI's `outputMode`:
   *
   * - `'server'`: the pages of `RenderMode.Prerender` routes are rendered at build time, into the
   *   directory of the client build, and the server serves them.
   * - `'static'`: for a site without a server. Redirects get a page too, and a route with
   *   `RenderMode.Server` fails the build.
   *
   * Not set (the default), the plugin does as for `'server'` when the app has a
   * `RenderMode.Prerender`, and only warns when it cannot prerender (see the README): the server then
   * renders these routes on request. In watch mode it always does.
   */
  outputMode?: 'server' | 'static'

  /**
   * Set to `false` to render `RenderMode.Prerender` routes on request instead of at build time
   * (default: `true`). Ignored when `outputMode` is set, as in the Angular CLI.
   */
  prerender?: boolean

  /**
   * Angular version to target.
   *
   * Controls which runtime instructions are emitted. For example, Angular 19
   * uses `ɵɵtemplate` for `@if`/`@switch` blocks, while Angular 20+ uses
   * `ɵɵconditionalCreate`/`ɵɵconditionalBranchCreate`.
   *
   * Also used when linking partially compiled libraries (`ɵɵngDeclare*`).
   *
   * Default: the version of `@angular/core` installed for Vite's `root`, or for
   * `workspaceRoot` without Vite (found in `node_modules` from there up), like
   * the package the app imports. When none is found, or it is a `0.0.0-...` build, the latest
   * Angular version is assumed.
   *
   * @example
   * ```ts
   * angular({ angularVersion: { major: 19, minor: 0, patch: 0 } })
   * ```
   */
  angularVersion?: AngularVersion

  /**
   * Optional callback to transform template content before compilation. Applied during both initial
   * build and HMR, and by `typeCheck`.
   */
  templateTransform?: (content: string, filePath: string) => string

  /**
   * Emit `ɵsetClassMetadata()` calls for TestBed support.
   *
   * Mirrors `ngc`'s behavior: when enabled, the original decorator metadata is
   * preserved on the compiled class wrapped in `(typeof ngDevMode === "undefined"
   * || ngDevMode) && …`, so production bundles tree-shake it away. Required for
   * TestBed APIs that recompile components with provider overrides. Resolved
   * `templateUrl`/`styleUrls` are inlined into the metadata as `template`/`styles`
   * to satisfy Angular's JIT `componentNeedsResolution` check.
   *
   * Default: `true` — matches `ngc`, which always emits class metadata.
   */
  emitClassMetadata?: boolean

  /**
   * Compilation mode.
   *
   * - `'full'` (default) emits fully-resolved Ivy definitions
   *   (`ɵɵdefineComponent`, `ɵɵdefineDirective`, …) — what application
   *   builds need.
   * - `'partial'` emits partial declarations (`ɵɵngDeclareComponent`,
   *   `ɵɵngDeclareDirective`, …) — what library builds publish. Consumer
   *   apps then run this package's linker (already integrated for
   *   library JavaScript, including workspace libraries) to expand the
   *   declarations back into full Ivy form at their build time.
   *
   * A `'partial'` build also leaves `ngDevMode` and the like, the build
   * optimizer and the downleveling of `async` to the app.
   *
   * Setting `'partial'` on an app build is almost certainly wrong: the
   * runtime needs full definitions and the linker only links JavaScript
   * files (libraries), never the app's TypeScript. Use it from a separate
   * library build pipeline
   * (e.g. rolldown/tsdown producing an FESM).
   *
   * @example
   * ```ts
   * angular({ compilationMode: 'partial' }) // ng-packagr-style library build
   * ```
   */
  compilationMode?: 'full' | 'partial'

  /**
   * Project-wide `preserveWhitespaces`: the default for components whose
   * decorator does not set it. Default: the value in the tsconfig, else `false`.
   */
  preserveWhitespaces?: boolean

  /**
   * Angular's `enableI18nLegacyMessageIdFormat` compiler option: `$localize`
   * messages carry their legacy ids (`:@@custom␟<sha1>␟<decimal>:text`).
   *
   * Enable it when the translation files are keyed by legacy message ids
   * (extracted with the legacy format). Default: the value in the tsconfig, else
   * `false`, as in the `tsconfig.json` that `ng new` generates (ngtsc has `true`).
   */
  enableI18nLegacyMessageIdFormat?: boolean

  /**
   * Angular's `i18nPreserveWhitespaceForLegacyExtraction` compiler option. When
   * `false`, message ids do not change with insignificant whitespace in the
   * template. Set it to the value that the translations were extracted with.
   * Default: the value in the tsconfig, else `true`, as in ngtsc.
   */
  i18nPreserveWhitespaceForLegacyExtraction?: boolean

  /**
   * Angular's `i18nNormalizeLineEndingsInICUs` compiler option. When `true`,
   * CRLF in the switch value of an ICU of a `templateUrl` file is read as LF,
   * as everywhere else in a template. Set it to the value that the
   * translations were extracted with. Default: the value in the tsconfig, else
   * `false`, as in ngtsc.
   */
  i18nNormalizeLineEndingsInICUs?: boolean

  /**
   * Angular's `onlyExplicitDeferDependencyImports` compiler option. When
   * `true`, `@defer` loads only the classes of `deferredImports` with a dynamic
   * `import()`, none of `imports`. Default: the value in the tsconfig, else
   * `false`, as in ngtsc.
   */
  onlyExplicitDeferDependencyImports?: boolean

  /**
   * Angular's `forbidOrphanComponents` compiler option: each component's
   * `ɵsetClassDebugInfo` call gets `forbidOrphanRendering: true`, so in dev mode
   * (with JIT support) the runtime throws NG0981 when a non-standalone component
   * is rendered before its NgModule was loaded.
   *
   * Only affects `compilationMode: 'full'` (partial output has no class debug
   * info). Default: the value in the tsconfig, else `false`, as in ngtsc.
   */
  forbidOrphanComponents?: boolean

  /**
   * Angular's `strictInjectionParameters` compiler option: a concrete
   * `@Injectable` whose constructor has a
   * parameter with no DI token fails the build (NG2003), unless its metadata
   * sets `useValue`, `useExisting`, `useClass` or `useFactory`. Without it, the
   * class's factory throws at run time instead. A concrete `@Injectable`,
   * `@Component` or `@Directive` that inherits such a constructor from a
   * decorated base also fails (NG2016), whether the base class is declared in
   * the same file or imported from another one (the class is compiled again
   * when that file changes); a base in a `.d.ts` file or in `node_modules` is
   * not checked. Not used with `jit`.
   *
   * Default: the value in the tsconfig (`ng new` writes `true`), else `false`, as
   * in ngtsc.
   */
  strictInjectionParameters?: boolean

  /**
   * Angular's `strictStandalone` compiler option: a component, directive or
   * pipe with `standalone: false` fails the build (NG2023). Not used with
   * `jit`.
   *
   * Default: the value in the tsconfig, else `false`, as in ngtsc.
   */
  strictStandalone?: boolean

  /**
   * Angular's `compileNonExportedClasses` compiler option: with `false`, a
   * class that its file doesn't export keeps its decorators and is not
   * compiled, unless it is a standalone component, directive or pipe. Not used
   * with `jit`.
   *
   * Default: the value in the tsconfig, else `true`, as in ngtsc.
   */
  compileNonExportedClasses?: boolean

  /**
   * Angular's `legacyOptionalChaining` compiler option: `a?.b` in a template
   * gives `null` for a missing `a`, not `undefined`. Default: as in ngtsc, `true`
   * before Angular 22, and since then the value in the tsconfig, else `false`.
   */
  legacyOptionalChaining?: boolean

  /**
   * Angular's `enableTemplateSourceLocations` compiler option: each template view
   * calls `ɵɵattachSourceLocations`, which puts a `data-ng-source-location`
   * attribute (`path@o:offset,l:line,c:column`) on every element. The call is not
   * dev-mode guarded, so it also runs in production builds. Full compilation and
   * Angular 19.1+ only. Default: the value in the tsconfig (which ngtsc reads
   * since Angular 22.1), else `false`.
   */
  enableTemplateSourceLocations?: boolean

  /**
   * The `rootDirs` compiler option: the project roots that output paths are
   * relative to (`ɵsetClassDebugInfo`'s `filePath`, the `ɵɵattachSourceLocations`
   * path, the names of `goog.getMsg` messages), like ngtsc's. Relative entries resolve
   * against `workspaceRoot`. Default: `[workspaceRoot]`, like ngtsc, which falls
   * back to the working directory (in an Angular CLI build, the workspace root),
   * so library files of a monorepo outside the app's Vite `root` still get one.
   */
  rootDirs?: string[]

  /**
   * Whether the file system tells `App.ts` from `app.ts`, like TypeScript's
   * `ts.sys.useCaseSensitiveFileNames`. When `false`, the paths made relative to
   * `rootDirs` (`ɵsetClassDebugInfo`'s `filePath`, the `ɵɵattachSourceLocations`
   * path) are lowercased, as ngtsc does. Default: checked on the project's file
   * system the way TypeScript checks it, so `false` on macOS and Windows by default.
   */
  caseSensitiveFileNames?: boolean

  /**
   * Packages the linker leaves partially compiled (`ɵɵngDeclare*`), in dev and
   * in builds, in Vite's transform pipeline and in the dependency optimizer.
   * An entry `pkg` or `pkg/*` matches `pkg` and its subpaths: a file by its
   * node_modules or Yarn cache path, or by the `name` of its nearest
   * `package.json`, such as the `dist/package.json` ng-packagr writes for a
   * workspace library (its secondary entry points match the library's name).
   *
   * Files of these packages keep their partial declarations, so the app needs
   * the JIT compiler (`@angular/compiler` loaded at runtime) to use them.
   * `platformBrowserDynamic()`, which loads it, is not replaced by
   * `platformBrowser()` then. A package that is compiled in full mode doesn't
   * need the JIT compiler, but its NgModules then export nothing to the
   * components of the app, as only the linker keeps that.
   *
   * A package in Vite's `optimizeDeps.exclude` is still linked.
   *
   * Default: none.
   */
  linkerExclude?: string[]
}

// Match all TypeScript files - we'll filter by @Component/@Directive decorator in the handler
const ANGULAR_TS_REGEX = /\.[cm]?tsx?$/
const NODE_MODULES_REGEX = /(?:^|[\\/])node_modules[\\/]/
// The name of a signal API ngtsc's implicit signal debugName transform names. Only the
// name is matched: the file has to import it, and a call can take any shape
// (`signal?.(0)`, `signal /* c */ (0)`, `input.required(`, `computed<T>(`, ...).
const SIGNAL_API_NAME_REGEX =
  /\b(?:signal|computed|linkedSignal|input|model|viewChild|viewChildren|contentChild|contentChildren|effect|afterRenderEffect|resource|httpResource)\b/
// What a class without a decorator can't have: a lifecycle hook, or a member with one of these
// decorators of `@angular/core`.
const LIFECYCLE_HOOK_REGEX =
  /\bng(?:OnChanges|OnInit|OnDestroy|DoCheck|After(?:View|Content)(?:Init|Checked))\b/
const MEMBER_DECORATOR_REGEX =
  /\b(?:Input|Output|HostBinding|HostListener|(?:View|Content)Child(?:ren)?)\b/
// What may export a name of another file: `export { a } from './b'`, or `export { a }` or
// `export default a` of an import.
const EXPORT_NAME_REGEX = /\bexport\s*(?:\{|default\s+[\w$]+\s*(?:;|$))/m
const IMPORT_REGEX = /\b(?:import|from)\b/
const DERIVED_CLASS_REGEX = /\bclass\b[^{;]*\bextends\b/
const TEMPLATE_REGEX = /\.html?$/
// At-rules of Tailwind CSS, which it replaces.
const TAILWIND_REGEX = /(?:^|[\s;{}])(@(?:apply|reference|theme|variant|tailwind))\b/
const DTS_REGEX = /\.d\.[cm]?ts$/
// A file the compiler can read a value from: TypeScript or JavaScript, `.d.ts` included.
const SCRIPT_REGEX = /\.[cm]?[jt]sx?$/
const JSON_REGEX = /\.json\w*$/
const ANGULAR_COMPONENT_PREFIX = '@ng/component'
const COMPONENT_MODULE_REGEX = /@ng\/component/
// How long after a compiled file the next one is taken to be of the same page load.
const MODULE_CACHE_IDLE_MS = 250
// How often a server loads the app again for changes that are not further apart than this.
const MAX_SERVER_RELOADS = 5
const SERVER_RELOADS_MS = 100

// Marks the instance `dtsPlugin` adds to tsdown's cjs declaration pass.
const TSDOWN_CJS_DTS = Symbol('oxc-angular:tsdown-cjs-dts')
// Marks a tsdown `inputOptions` that `dtsPlugin` already wrapped.
const TSDOWN_WRAPPED = Symbol.for('oxc-angular:tsdown-input-options')

/**
 * `ResolvedResources` as the plugin builds it: NAPI-RS binds its `HashMap`s
 * to plain objects at runtime, despite the `Map` type in index.d.ts.
 */
interface PlainResources {
  templates: Record<string, string>
  styles: Record<string, string[]>
  processedStyles?: ProcessedStyle[]
}

/** Inline styles that are compiled. */
interface InlineStyles {
  processed: ProcessedStyle[]
  /** Whether that changed one. */
  changed: boolean
  /** The files they are built from. */
  deps: Set<string>
}

/**
 * What an update is compiled with for a template file that is empty, and compiles to the same: for
 * one without any text, the compiler returns no update, since the file may be being saved.
 * `readModifiedFile` waits for that.
 */
const EMPTY_TEMPLATE = '<!---->'

/** The templates and stylesheets of a component, as it names them. */
interface ResourceUrls {
  templateUrls: string[]
  /** Its `styleUrls`, and the stylesheet links of its template. */
  styleUrls: string[]
}

/** What a component is compiled from, besides the rest of its file. */
interface ComponentContent {
  /** `HmrComponent.fingerprint`. Unset when the pages can have different ones. */
  fingerprint: string | undefined
  /** The text of each template, and the CSS of each stylesheet, by the path. */
  resources: Map<string, string | undefined>
  /** The CSS of its inline styles, or of all in its file. Unset when the pages can have another. */
  inlineStyles: (InlineStyle & { css: string | undefined })[]
}

/** What the open pages have of a component. */
interface LiveComponent extends ComponentContent {
  /** What the pages have that have loaded it since the last update was sent. */
  loaded?: ComponentContent
  /** The timestamp of the last update that was sent before what a page loaded was compiled. */
  compiledAfter?: number
  /**
   * Of one that was sent while that was compiled, or that has what is not in it: the page may have
   * what was before the edit.
   */
  outdatedBy?: number
}

/** An update of a component that a page got. */
interface ServedUpdate {
  timestamp: number
  /** Empty for one that failed. */
  hmrModule: string
  content: ComponentContent | undefined
  /** When that was done, as `performance.now()`. */
  compiledAt: number
}

/** How often a server was told to load the app again, see `reloadServer`. */
interface ServerReloads {
  count: number
  /** Until no other change follows. */
  timer?: ReturnType<typeof setTimeout>
  /** If it was not told of a change: how often the pages were told to load again before that. */
  pageReloads?: number
}

const findStyle = <T extends InlineStyle>(styles: T[], { source, templateUrl }: InlineStyle) =>
  styles.find((style) => style.source === source && style.templateUrl === templateUrl)

/** A build outside Vite: what its plugin hooks tell that Vite has in its config. */
interface RolldownBuild {
  cwd: string
  /** Rolldown's own `tsconfig` option, when it is a path. */
  tsconfig?: string
  /** Whether it runs again when a file changes. */
  watch: boolean
}

/** What the styles of one module share while they are compiled. */
interface StyleContext {
  /** Styles that failed to compile. */
  errors: ReportedError[]
  /** Minifies the CSS of a library: the compiler does not. Unset if it stays as it is. */
  minify?: (css: string) => string
  /** Files the styles refer to. Unset without a config. */
  assets?: StyleAssets
  /** The config to compile them with. Default: the last resolved one. */
  config?: ResolvedConfig
}

function plainResources(resources: ResolvedResources): PlainResources {
  return resources as unknown as PlainResources
}

/**
 * The file a component's `templateUrl` or `styleUrl` names. As in the Angular
 * CLI (`resourceNameToFileName`), it is relative to the component's directory,
 * also with a leading `/`.
 */
function resourcePath(componentDir: string, url: string): string {
  return join(componentDir, url)
}

/**
 * True for the compiler's COMPONENT_RESOURCE_NOT_FOUND error (NG2008): a
 * `templateUrl`, `styleUrl(s)` entry or template stylesheet `<link>` missing
 * from the resources.
 */
function isResourceNotFound(diagnostic: OxcError): boolean {
  return diagnostic.code?.name === 'NG2008'
}

/**
 * True when `mod` is the module graph node for `normalizedFile` itself, and
 * not a postfixed variant of it.
 *
 * Vite sets `mod.file` to `cleanUrl(mod.id)`, which strips `?` and `#`, so a
 * template that application code also imports as `./tpl.html?raw` is filed
 * under the same `file` and appears in `ctx.modules` too. Matching on `id`
 * keeps the two apart: an exact match means same file, no postfix.
 */
function isModuleForFile(mod: ModuleNode, normalizedFile: string): boolean {
  return !!mod.id && normalizePath(mod.id) === normalizedFile
}

function cssPluginOf(config: ResolvedConfig): object | undefined {
  // Tests hand the hooks a partial config.
  return config.plugins?.find((plugin) => plugin.name === 'vite:css')
}

/**
 * Whether `mod` is the `.ts` file `file` of the project, and code imports it: the page shows
 * something of it. Not if only a stylesheet does, which Tailwind makes of the class names in it. Vite
 * would stop at a component, which accepts its own updates, and update nothing in the page.
 */
function isImportedScript(mod: EnvironmentModuleNode, file: string): boolean {
  return (
    mod.id === file &&
    ANGULAR_TS_REGEX.test(file) &&
    !NODE_MODULES_REGEX.test(file) &&
    [...mod.importers].some((importer) => importer.type !== 'css')
  )
}

/**
 * Make `mod` its own HMR boundary, so an update stops there instead of
 * propagating to the modules that import it.
 *
 * On the deprecated mixed module node, `isSelfAccepting` is a prototype
 * getter with no setter. The flag therefore goes on the client-environment
 * node it delegates to, which is both writable and the node Vite reads when
 * it propagates the update. The node is mutated in place: a spread copy
 * would drop every prototype getter, including the `id` Vite matches on.
 */
function markModuleSelfAccepting(mod: ModuleNode): void {
  const clientModule = (mod as { _clientModule?: { isSelfAccepting?: boolean } })._clientModule
  if (clientModule) {
    clientModule.isSelfAccepting = true
  }
}

/**
 * Adds the module of a template to the graph, as `addWatchFile` in `transform` does. A template
 * that an update added is in no graph, and Vite reloads the page for an `.html` file without a
 * module.
 */
async function addTemplateModule<T>(
  moduleGraph: { ensureEntryFromUrl?: (url: string) => Promise<T> },
  normalizedFile: string,
): Promise<T | undefined> {
  // Tests hand the hooks a partial graph.
  return moduleGraph.ensureEntryFromUrl?.(posix.join('/@fs/', normalizedFile))
}

type GraphNode = {
  id: string | null
  isSelfAccepting?: boolean
  importers: Set<GraphNode>
  acceptedHmrDeps: Set<GraphNode>
}

/**
 * Whether Vite reloads the page when `mod` changes: on some way to an entry, no
 * module accepts the update. A module without a known flag was not loaded yet.
 */
function reloadsPage(mod: GraphNode, seen = new Set<GraphNode>()): boolean {
  if (mod.isSelfAccepting !== false || seen.has(mod)) return false
  seen.add(mod)
  const importers = [...mod.importers]
  return (
    importers.length === 0 ||
    importers.some((importer) => !importer.acceptedHmrDeps.has(mod) && reloadsPage(importer, seen))
  )
}

/** A component stylesheet after `preprocessCSS`, with the source it came from. */
type CompiledStyle = {
  source: string
  code: string
  deps: string[] | undefined
}

type InlineBuildMinifyOptions = {
  cssMinify?: boolean | string
  minify?: boolean | string
}

function resolveMinifyComponentStyles(
  option: PluginOptions['minifyComponentStyles'],
  isBuild: boolean,
  inlineBuild?: InlineBuildMinifyOptions,
  outputMinify?: unknown,
  resolvedBuild?: ResolvedConfig['build'],
): boolean {
  if (typeof option === 'boolean') {
    return option
  }

  if (!isBuild) {
    return false
  }

  if (inlineBuild?.cssMinify !== undefined) {
    return inlineBuild.cssMinify !== false
  }

  if (inlineBuild?.minify !== undefined) {
    return inlineBuild.minify !== false
  }

  if (outputMinify !== undefined) {
    return outputMinify !== false
  }

  if (resolvedBuild?.cssMinify !== undefined) {
    return resolvedBuild.cssMinify !== false
  }

  return resolvedBuild?.minify !== false
}

// The part of Vitest's `configureVitest` context the plugin reads, typed
// here so the plugin does not depend on Vitest's types.
interface VitestWatcherLike {
  on(event: string, listener: (file: string) => void): unknown
  emit?(event: string, file: string): unknown
  add?(file: string): unknown
}

interface VitestPluginContextLike {
  vitest: {
    vite?: {
      watcher?: VitestWatcherLike
      config?: { root: string }
    }
  }
  defineCacheKeyGenerator?: DefineCacheKeyGenerator
  /** Its name in Vitest 4.1. */
  experimental_defineCacheKeyGenerator?: DefineCacheKeyGenerator
}

type DefineCacheKeyGenerator = (
  generator: (file: {
    environment: DevEnvironment
    id: string
    sourceCode: string
  }) => string | false,
) => void

interface VitestPluginHooks {
  configureVitest?: (context: VitestPluginContextLike) => void
}

/** What the builds of one `angular()` call share: nothing that is of one of them. */
interface SharedState {
  /**
   * By their CSS plugin of Vite: each environment of an app build has its own config, and with
   * `builder.sharedPlugins`, they share that plugin.
   */
  styleConfigs: WeakMap<object, ResolvedConfig>
  /** What compiles the styles of builds outside Vite, by their root. */
  rolldownStyles: Map<string, RolldownStyles>
  /** What was warned of, by folder: the formats of tsdown are builds of one library. */
  warnings: Set<string>
  /** The folders of builds that emit declarations, see `fileReplacementsPlugin`. */
  declarationDirs: Set<string>
}

/**
 * Create the Angular Vite plugin.
 */
export function angular(options: PluginOptions = {}): Plugin[] {
  const shared: SharedState = {
    styleConfigs: new WeakMap(),
    rolldownStyles: new Map(),
    warnings: new Set(),
    declarationDirs: new Set(),
  }
  return pluginsPerBuild(() => pluginsOfBuild(options, shared))
}

// The configs with a warning of an old Angular, by what Vite resolves them from: `vite build --app`
// does that again for each environment, and a dev server when it restarts.
const warnedOfVersion = new WeakSet<object>()

/** The plugins of `angular(options)` for one build or server, with all it knows of the project. */
function pluginsOfBuild(options: PluginOptions, shared: SharedState): Plugin[] {
  let workspaceRoot = options.workspaceRoot ?? process.cwd()
  // This instance only collects declarations in tsdown's cjs declaration
  // pass, for its `.d.cts` (see `dtsPlugin`).
  const tsdownCjsDtsPass = (options as { [TSDOWN_CJS_DTS]?: boolean })[TSDOWN_CJS_DTS] === true

  // By absolute path. Read when the first module is resolved.
  const fileReplacements: Record<string, string> = {}
  function addFileReplacements(): void {
    for (const file of Object.keys(fileReplacements)) delete fileReplacements[file]
    for (const replacement of options.fileReplacements ?? []) {
      fileReplacements[resolve(workspaceRoot, replacement.replace)] = resolve(
        workspaceRoot,
        replacement.with,
      )
    }
  }
  addFileReplacements()

  // Resolve options
  const pluginOptions = {
    inlineStylesExtension: options.inlineStylesExtension ?? 'css',
    jit: options.jit ?? false,
    liveReload: options.liveReload ?? true,
    sourceMap:
      typeof options.sourceMap === 'boolean'
        ? options.sourceMap
        : (options.sourceMap?.scripts ?? true),
    // Like Angular CLI's `normalizeSourceMaps`, vendor maps are off unless the
    // object form turns them on; `sourceMap: true` only covers scripts.
    vendorSourceMap: typeof options.sourceMap === 'object' && (options.sourceMap.vendor ?? false),
    // Without the option, the installed version once Vite's root is known.
    angularVersion: options.angularVersion,
    emitClassMetadata: options.emitClassMetadata ?? true,
    compilationMode: options.compilationMode ?? 'full',
  }

  // What the output also depends on, from `options` and, once it is known, the tsconfig: see
  // `readTsconfigOptions`.
  let compilerOptions = outputOptions(options)

  // ngtsc makes output paths relative to its root dirs (`rootDir`, else the
  // working directory); `workspaceRoot` (the working directory by default)
  // stands in for them. Vite and Rolldown name a file by its real path, so a
  // root that is a link, or below one, is also in the list as what it is.
  let rootDirs: string[] | undefined
  function outputRootDirs(): string[] {
    rootDirs ??= [
      ...new Set(
        (options.rootDirs?.map((dir) => resolve(workspaceRoot, dir)) ?? [workspaceRoot]).flatMap(
          (dir) => [dir, realPathOrSelf(dir)],
        ),
      ),
    ]
    return rootDirs
  }

  // JIT apps load the runtime compiler first (see `jit`). Library builds
  // (partial output, tsdown's declaration pass) keep their output as it is.
  const loadsJitCompiler =
    pluginOptions.jit && pluginOptions.compilationMode !== 'partial' && !tsdownCjsDtsPass

  // Not in tsdown's cjs declaration pass: that instance's plugin list keeps
  // only the Angular plugins, so this one's hooks would never run, and the
  // `.d.cts` must describe the same files as the main pass's `.d.ts`, which
  // keeps the originals (tsdown `dts`).
  const replacementsPlugin =
    options.fileReplacements && !tsdownCjsDtsPass
      ? fileReplacementsPlugin(fileReplacements, shared)
      : undefined

  // Checked once on first use.
  let isDiskCaseSensitive: boolean | undefined
  const checkDisk = () => (isDiskCaseSensitive ??= isFileSystemCaseSensitive(workspaceRoot))
  function useCaseSensitiveFileNames(): boolean {
    return options.caseSensitiveFileNames ?? checkDisk()
  }

  // The `angularVersion` option, else the `@angular/core` version installed
  // for the Vite root `root` (looked up once per root).
  let installed: { root: string; version: AngularVersion | undefined } | undefined
  function angularVersionFor(root: string): AngularVersion | undefined {
    if (options.angularVersion) return options.angularVersion
    if (!installed || installed.root !== root) {
      installed = { root, version: installedAngularVersion(root) }
    }
    return installed.version
  }

  let resolvedConfig: ResolvedConfig
  // If the root of that is not spelled like its real path.
  let rootNames: RootNames | undefined
  // A build outside Vite (plain Rolldown, tsdown), which calls no hook of Vite.
  let rolldownBuild: RolldownBuild | undefined
  const { styleConfigs } = shared
  // Those that the compiler leaves to TypeScript.
  const nativeDecorators = new NativeDecorators()
  // What compiles the styles of `rolldownBuild`.
  let rolldownStyles = new RolldownStyles()
  // What compiles the styles if another copy of Vite runs than the one that is imported here, by its
  // configs. Not set if it is the same.
  let otherViteStyles: Map<ResolvedConfig, RolldownStyles> | undefined
  // The next `buildStart` is the first of a server, a build, or a build that watches.
  let isFirstBuild = true
  // `vite preview` serves a finished build and compiles nothing.
  let previewOnly = false
  let viteServer: ViteDevServer | undefined
  // Vitest's root server watcher, set only in a `test.projects` entry, where
  // the project's own server does not watch (see `configureVitest`).
  let vitestRootWatcher: VitestWatcherLike | undefined
  let watchMode = false
  let inlineBuild: InlineBuildMinifyOptions | undefined
  let outputMinify: unknown

  // Not for a build that nothing watches. The `caseSensitiveFileNames` option may
  // be set for the output alone.
  const fileNames = new FileNames(
    () => (watchMode || !!resolvedConfig?.build?.watch || !!rolldownBuild?.watch) && !checkDisk(),
  )

  // Watch a resource or preprocessor dependency, which may lie outside the
  // root. In a Vitest `test.projects` entry the project's watcher does
  // nothing, so add it to Vitest's root watcher too.
  //
  // Once: many files are read for many components, and a watcher looks at the
  // disk each time it is handed one. An event may mean that the file is gone,
  // and the watcher with it, so `invalidateCachedFile` forgets the file (a
  // normalized path).
  const watchedFiles = new Set<string>()
  function watchFile(file: string, normalizedFile = normalizePath(file)): void {
    if (watchedFiles.has(normalizedFile)) return
    watchedFiles.add(normalizedFile)
    const name = fileNames.add(file)
    viteServer?.watcher?.add?.(name)
    vitestRootWatcher?.add?.(name)
  }

  // The same for a script file that the compiler read, by its name below the root: the watcher of the
  // root may have it already, and would report each edit of it twice.
  function watchScript(file: string, normalizedFile: string): void {
    if (!rootNames) return watchFile(file, normalizedFile)
    const name = rootNames.byRoot(normalizedFile)
    if (watchedFiles.has(name)) return
    watchFile(fileNames.ofScript(name === normalizedFile ? file : name), name)
  }

  // For each component .ts file, the set of component class names declared
  // inside it. A file can legally have multiple @Component classes — Angular
  // emits per-component HMR updates and we mirror that here.
  const componentsByFile = new Map<string, Set<string>>()

  // The ones of them with a component that has no HMR code
  // (`TransformResult.hasComponentWithoutHmr`): only a reload shows a new
  // template or stylesheet of it.
  const filesWithoutHmr = new Set<string>()

  // Files whose transform ended with an error since the pages were last told to
  // load again. A page has no module for them, so nothing in it can take an HMR
  // update: an edit of the file, or of one it is compiled from, may fix the
  // error and reloads the page. Also when the file has compiled since: that is
  // for another page, which asked for it before the watcher noticed the edit.
  const failedFiles = new Set<string>()

  // Cache for resolved resources
  const resourceCache = new Map<string, string>()

  // Preprocessor dependencies of each compiled style (Sass partials pulled in
  // through `@use`/`@import`/`meta.load-css`, Less imports, ...), plus the
  // reverse map from each dependency to the styles compiled from it, so that
  // editing a shared partial invalidates and re-dispatches every component
  // style built on top of it.
  const styleDepsCache = new Map<string, string[]>()
  const styleDepOwners = new Map<string, Set<string>>()

  // Every file used as a direct `styleUrl` of some component (normalized
  // paths). Tracked independently of `styleDepsCache`: a direct style that
  // fails preprocessing never gets a deps-cache entry, yet must still be
  // refreshed (and its now-valid imports registered) once the developer fixes
  // it. Keys are normalized so lookups from `handleHotUpdate` match on
  // Windows, where cache keys keep the platform-native separators.
  const directStyleUrls = new Set<string>()

  // Every file used as a direct `templateUrl` of some component (normalized
  // paths). A templateUrl is not required to end in `.html`, so template
  // ownership is tracked by this ROLE set, not by file extension.
  const directTemplateUrls = new Set<string>()

  // Direct component owners of each compiled style (normalized style path →
  // component files referencing it as a styleUrl). A style shared by several
  // components must dispatch HMR to every one of them when the style or one of
  // its preprocessor deps changes. Of the components in one file,
  // `componentsUsing` tells which have it.
  const styleComponentOwners = new Map<string, Set<string>>()

  // Direct component owners of each external template (normalized template
  // path → component files referencing it as a templateUrl). Mirrors
  // `styleComponentOwners`: a template shared by several component files must
  // dispatch HMR to every one of them when it changes (issue #445).
  const templateComponentOwners = new Map<string, Set<string>>()

  // The resources (normalized) each component file was last registered for in
  // the two maps above, to find its old entries by.
  const componentResources = new Map<string, Set<string>>()

  function ownResource(resource: string, owner: string): void {
    let resources = componentResources.get(owner)
    if (!resources) componentResources.set(owner, (resources = new Set()))
    resources.add(resource)
  }

  function addOwner(owners: Map<string, Set<string>>, resource: string, owner: string): void {
    const known = owners.get(resource)
    if (known) known.add(owner)
    else owners.set(resource, new Set([owner]))
  }

  function removeOwner(owners: Map<string, Set<string>>, resource: string, owner: string): void {
    const known = owners.get(resource)
    if (known?.delete(owner) && known.size === 0) owners.delete(resource)
  }

  // Script files the compiler read for a compiled file in serve mode
  // (`result.dependencies` minus templates and stylesheets): an inlined
  // `const enum` read, a decorator-metadata value imported from another
  // file. The read often leaves no import in the output, so Vite's module
  // graph does not link the file to its reader, and an edit to it would
  // leave the reader's cached transform stale. `scriptDepReaders` maps each
  // such file (normalized) to the module ids that read it; `readerScriptDeps`
  // is the reverse, used to prune a reader's old entries.
  const scriptDepReaders = new Map<string, Set<string>>()
  const readerScriptDeps = new Map<string, Set<string>>()

  // `normalizePath` of the files the compiler read. They are thousands for each
  // compiled file, mostly the same: each is normalized once, and what is
  // recorded of the files has one string for it.
  const normalizedPaths = new Map<string, string>()
  function normalizeDep(file: string): string {
    let normalized = normalizedPaths.get(file)
    if (normalized === undefined) {
      normalized = normalizePath(file)
      normalizedPaths.set(file, normalized)
    }
    return normalized
  }

  // Replace what `reader` was last recorded to read with `deps` (normalized). A file with two names
  // (see `RootNames`) is recorded by both: Vite and the watcher can have either.
  function recordScriptDeps(reader: string, deps: Iterable<string>): void {
    const fresh = new Set<string>()
    for (const normalizedDep of deps) {
      const otherName = rootNames?.other(normalizedDep)
      if (
        normalizedDep === reader ||
        otherName === reader ||
        !SCRIPT_REGEX.test(normalizedDep) ||
        directTemplateUrls.has(normalizedDep) ||
        directStyleUrls.has(normalizedDep)
      ) {
        continue
      }
      fresh.add(normalizedDep)
      if (otherName !== undefined) fresh.add(otherName)
    }
    for (const oldDep of readerScriptDeps.get(reader) ?? []) {
      if (fresh.has(oldDep)) continue
      // Not found this time. The code for another environment may still have a value of it.
      if (existsSync(oldDep)) removeOwner(scriptDepReaders, oldDep, reader)
      else fresh.add(oldDep)
    }
    if (fresh.size === 0) readerScriptDeps.delete(reader)
    else readerScriptDeps.set(reader, fresh)
    for (const dep of fresh) addOwner(scriptDepReaders, dep, reader)
  }

  // The files that are compiled from `file`: the readers of a script file, and
  // the components with the template or stylesheet, directly or through what
  // the stylesheet imports.
  function readersOf(file: string): Set<string> {
    const normalizedFile = normalizePath(file)
    const styles = [normalizedFile, ...(styleDepOwners.get(normalizedFile) ?? [])]
    return new Set([
      ...(scriptDepReaders.get(normalizedFile) ?? []),
      ...(templateComponentOwners.get(normalizedFile) ?? []),
      ...styles.flatMap((style) => [...(styleComponentOwners.get(style) ?? [])]),
    ])
  }

  // In JIT mode, templates and styles are modules of their own. The files (normalized) that each
  // style was compiled from, or that have the error of a module, and the reverse.
  const jitResourceFiles = new Map<string, string[]>()
  const jitResourceReaders = new Map<string, Set<string>>()

  function setJitResourceFiles(id: string, files: string[]): void {
    for (const file of jitResourceFiles.get(id) ?? []) removeOwner(jitResourceReaders, file, id)
    const normalizedFiles = files.map(normalizePath)
    jitResourceFiles.set(id, normalizedFiles)
    for (const file of normalizedFiles) addOwner(jitResourceReaders, file, id)
  }

  // The files (normalized) that `module` is compiled from: `readersOf` has it for all of them that
  // are not just any asset.
  function* filesOf(module: string): Iterable<string> {
    yield* readerScriptDeps.get(module) ?? []
    yield* jitResourceFiles.get(module) ?? []
    for (const resource of componentResources.get(module) ?? []) {
      yield resource
      yield* styleDepsCache.get(resource) ?? []
    }
  }

  const fileChanges = new FileChanges(
    (file) => new Set([...readersOf(file), ...(jitResourceReaders.get(normalizePath(file)) ?? [])]),
    updateMissed,
  )

  // Drop the cached transform of the modules `ids`, so the next request (after
  // the reload `handleHotUpdate` or Vite sends) compiles them again. For the
  // files that read a changed one: most of what they read is kept out of the
  // module graph (see `transform`), so Vite only invalidates the file's own
  // modules.
  // In every environment's module graph: `server.moduleGraph` only covers
  // the client and SSR ones, and a reader in another environment that still
  // imports the file would only be soft-invalidated and keep its old output.
  function invalidateModules(ids: Iterable<string>, server: ViteDevServer): void {
    // A Vite 8 server always has `environments`; the fallback keeps a server
    // object with only `moduleGraph` working.
    // Method syntax: the client/SSR graph and an environment's graph take
    // different node types.
    type Graph = {
      getModuleById(id: string): object | undefined
      invalidateModule(mod: never): void
      _hasResolveFailedErrorModules?: ReadonlySet<object>
    }
    const graphs: Graph[] = server.environments
      ? Object.values(server.environments).map((environment) => environment.moduleGraph)
      : [server.moduleGraph]
    for (const id of ids) {
      for (const moduleGraph of graphs) {
        const mod = moduleGraph.getModuleById(id)
        if (!mod) continue
        // Its template was deleted once it was compiled: Vite did not find that,
        // which the page has an error of. It is forgotten with the module.
        if (moduleGraph._hasResolveFailedErrorModules?.has(mod)) failedFiles.add(id)
        moduleGraph.invalidateModule(mod as never)
      }
    }
  }

  /** The server environments that have a module of one of `files`. */
  function serversWith(files: string[], server: ViteDevServer): DevEnvironment[] {
    return Object.values(server.environments ?? {}).filter(
      ({ config, moduleGraph }) =>
        config.consumer === 'server' &&
        files.some((file) => moduleGraph.getModulesByFile(file)?.size),
    )
  }

  // The files with a component that were compiled for a server.
  const serverComponents = new Set<string>()

  // Have `servers` evaluate all components again. `ssrLoadModule` only
  // evaluates a changed module and the ones that import it. The first render of
  // a component keeps the components of its template, and one of an NgModule
  // does not import them: it would render the old ones. The code of the
  // components stays (a soft invalidation), and other modules of the app keep
  // their state.
  function renewComponents(servers: DevEnvironment[]): void {
    for (const { moduleGraph } of servers) {
      const seen = new Set<EnvironmentModuleNode>()
      for (const id of serverComponents) {
        const mod: (EnvironmentModuleNode & { invalidationState?: unknown }) | undefined =
          moduleGraph.idToModuleMap.get(id)
        // Else nobody has asked for it since the last time. A change of branch can edit very many
        // files at once.
        if (mod && !mod.invalidationState) {
          // Since Vite 8.4, its types leave out that it can be soft.
          const invalidate = moduleGraph.invalidateModule as (
            ...args: [...Parameters<typeof moduleGraph.invalidateModule>, isSoft?: boolean]
          ) => void
          invalidate.call(moduleGraph, mod, seen, undefined, false, true)
        }
      }
    }
  }

  // How often each server was told lately, see `reloadServer`.
  const serverReloads = new Map<DevEnvironment, ServerReloads>()

  // Have the module runner of a server load the app again for a change of
  // `files`. It takes no component updates, and Vite tells it nothing:
  // `handleHotUpdate` drops the module of a changed script, and no server module
  // is known to use a template or stylesheet.
  //
  // Before the page is told, if possible: one that shows an error loads again at
  // once, and a request that the runner answers while it drops its modules gets
  // parts of two copies of `@angular/core` (NG0203).
  //
  // The runner loads the app as often as it is told. So it is only told of the first files of very
  // many that change at once (of another branch), and once more after the last one.
  function reloadServer(server: DevEnvironment, files: string[]): void {
    const { moduleGraph, hot } = server
    const reloads: ServerReloads = serverReloads.get(server) ?? { count: 0 }
    serverReloads.set(server, reloads)
    clearTimeout(reloads.timer)
    reloads.timer = setTimeout(() => {
      serverReloads.delete(server)
      if (reloads.pageReloads === undefined) return
      hot.send({ type: 'full-reload', path: '*' })
      // The page can have what the server rendered before that.
      if (viteServer && reloads.pageReloads !== pageReloads) reloadPage(viteServer)
    }, SERVER_RELOADS_MS)
    reloads.timer.unref?.()
    if (++reloads.count > MAX_SERVER_RELOADS) {
      reloads.pageReloads ??= pageReloads
      return
    }
    const loaded = files.filter((file) => moduleGraph.getModulesByFile(file)?.size)
    // The runner loads the entry points that import `triggeredBy`, else all.
    const triggeredBy = loaded.length === 1 ? loaded[0] : undefined
    hot.send({ type: 'full-reload', path: '*', triggeredBy })
  }

  // With `server.hmr: false` (always under Vitest) Vite never calls
  // `handleHotUpdate`, so nothing above would invalidate the readers of a
  // changed file. There the files `reader` reads join the module graph as
  // its imports instead, as styles and templates do (see `transform`):
  // Vitest finds the tests to re-run through the edge, and Vite drops the
  // reader's cached transform. Call after `recordScriptDeps(reader, ...)`.
  function addScriptDepEdges(reader: string, addWatchFile: (file: string) => void): void {
    if (resolvedConfig?.server?.hmr !== false) return
    for (const dep of readerScriptDeps.get(reader) ?? []) addWatchFile(dep)
  }

  // Record the preprocessor dependencies of a compiled style and rebuild the
  // reverse map (dep -> owning styles). Replaces any previous registration for
  // the style, so it is safe to call again whenever the style is (re)compiled
  // with fresh deps — the initial transform, or HMR after the style file
  // changed its `@use`/`@import` list. The style itself is never registered as
  // its own dependency.
  function registerStyleDeps(stylePath: string, deps: Iterable<string> | undefined): void {
    const normalizedStylePath = normalizePath(stylePath)
    const fresh = deps ? Array.from(deps, (dep) => normalizePath(dep)) : []

    // Drop this style from its previously registered deps' owner sets.
    for (const oldDep of styleDepsCache.get(normalizedStylePath) ?? []) {
      removeOwner(styleDepOwners, oldDep, normalizedStylePath)
    }

    styleDepsCache.set(normalizedStylePath, fresh)

    // Register this style as an owner of each fresh dep. Cache keys and owner
    // values are normalized so lookups from handleHotUpdate (which receives
    // normalized ctx.file paths) match on Windows, where path.resolve keeps
    // backslashes.
    for (const dep of fresh) {
      if (dep !== normalizedStylePath) addOwner(styleDepOwners, dep, normalizedStylePath)
    }
  }

  function addStyleDep(stylePath: string, dep: string): void {
    const known = styleDepsCache.get(normalizePath(stylePath)) ?? []
    if (!known.includes(normalizePath(dep))) registerStyleDeps(stylePath, [...known, dep])
  }

  // `preprocessCSS` output for each component stylesheet (normalized path),
  // tagged with the source text it was built from. Without it one stylesheet
  // edit is preprocessed up to three times: by `refreshStyleDeps` in
  // `handleHotUpdate`, by the `@ng/component` endpoint, and by the next
  // `transform` of the component.
  //
  // An entry only lives for one HMR cycle: `handleHotUpdate` clears the map
  // as it starts. The output can depend on files that are not in the
  // reported `deps` (Tailwind scans templates for class names), so a later
  // template edit must still rebuild the styles the endpoint serves, as it
  // always has.
  const compiledStyles = new Map<string, CompiledStyle>()
  // Called when a file was created or deleted, or may have been since the last
  // build or since something failed, see `renewStyleImports`.
  let renewImports: (() => void) | undefined
  // Bumped with every clear, so a compile that started in an earlier cycle
  // cannot store its (possibly stale) output in the new one.
  let styleCycle = 0

  function startStyleCycle(): void {
    styleCycle++
    compiledStyles.clear()
  }

  // What the compiler finds out about the files compiled files import, shared
  // by the files of a build or a page load: without it, each file resolves its
  // imports and checks what they lead to again. It does not look at the disk
  // for what it knows. So a file event drops what it knows of that file, and
  // all for a file that is new or gone. And all is cleared before the first
  // file that is compiled after a moment without any (an event may be late or,
  // for a file nobody watches, never come). Not in a build that Vite runs once,
  // where the next `buildStart` does that.
  //
  // The updates of components go on with what the page was compiled with.
  const moduleCache = new ModuleCache()
  // How often it dropped something.
  let moduleCacheChanges = 0
  // Whether the next file that is compiled is of another page load.
  let startsLoad = false
  let compiling = 0
  let idleTimer: ReturnType<typeof setTimeout> | undefined

  function clearModuleCache(): void {
    moduleCacheChanges++
    startsLoad = false
    moduleCache.clear()
  }

  // A `package.json` or tsconfig can change where all imports lead.
  function evictFromModuleCache(file: string): void {
    if (JSON_REGEX.test(file)) {
      outputKey = undefined
      return clearModuleCache()
    }
    moduleCacheChanges++
    moduleCache.evict(file)
  }

  // Whether something has failed to compile since `forgetMissingFiles` was
  // called, maybe because of one.
  let mayMissFile = false

  // Look for the files anew that were not there for the compiler, or for an
  // import of a stylesheet.
  function forgetMissingFiles(): void {
    mayMissFile = false
    clearModuleCache()
    renewImports?.()
  }

  // Keep what `moduleCache` knows while `work` runs.
  async function keepModuleCache<T>(work: () => Promise<T>): Promise<T> {
    compiling++
    clearTimeout(idleTimer)
    try {
      return await work()
    } finally {
      if (
        --compiling === 0 &&
        (resolvedConfig?.command !== 'build' || resolvedConfig.build?.watch) &&
        rolldownBuild?.watch !== false
      ) {
        idleTimer = setTimeout(() => {
          if (viteServer && pluginOptions.liveReload) startsLoad = true
          else clearModuleCache()
        }, MODULE_CACHE_IDLE_MS)
        idleTimer.unref?.()
      }
    }
  }

  // Run a compiler call with the shared module cache. When a file changes
  // meanwhile, run it again without: the result may hold what was known of
  // the file before.
  function withModuleCache<T>(
    call: (modules?: ModuleCache) => Promise<T>,
    isUpdate = false,
  ): Promise<T> {
    return keepModuleCache(async () => {
      if (startsLoad && !isUpdate) clearModuleCache()
      const changes = moduleCacheChanges
      const result = await call(moduleCache)
      return changes === moduleCacheChanges ? result : await call()
    })
  }

  // Have the bundler of a build watch `files`. The compiler can read thousands
  // of files for each one it compiles, and a call of `addWatchFile` goes to
  // Rolldown: not worth it when Vite builds once, which looks at none of them.
  // (Another tool may want them all the same, as the bundle's `watchFiles`. Vite
  // does in `vite build --watch`, for a web worker: it bundles that once each time.)
  function addWatchFiles(
    context: Pick<Rolldown.PluginContext, 'addWatchFile'> & {
      environment?: object
      meta?: { watchMode: boolean }
    },
    files: Iterable<string>,
  ): void {
    const isWatched = context.meta?.watchMode !== false || resolvedConfig?.build?.watch
    if (context.environment && !isWatched) return
    for (const file of files) context.addWatchFile(fileNames.add(file))
  }

  /** Compiles the module `id` with `compile`, whose error is one that the page shows. */
  async function trackCompilation<T>(id: string, compile: () => Promise<T> | T): Promise<T> {
    if (!viteServer) return compile()
    const compilation = fileChanges.start()
    let hasFailed = true
    try {
      const result = await compile()
      hasFailed = false
      return result
    } finally {
      mayMissFile ||= hasFailed
      fileChanges.end(compilation, [id], () => filesOf(id), hasFailed, viteServer)
    }
  }

  type TransformHandler = Extract<NonNullable<Plugin['transform']>, (...args: never[]) => unknown>

  function trackTransform(transform: TransformHandler): TransformHandler {
    return function (code, id, options) {
      return trackCompilation(id, async () => {
        try {
          return await transform.call(this, code, id, options)
        } catch (error) {
          failedFiles.add(id)
          throw error
        }
      })
    }
  }

  function transformFile(
    code: string,
    id: string,
    transformOptions: TransformOptions,
    resources: ResolvedResources,
  ): Promise<TransformResult> {
    return withModuleCache((modules) =>
      transformAngularFile(code, id, transformOptions, resources, modules),
    )
  }

  // Drop what is cached from a changed file. Called by `watchChange` and
  // `handleHotUpdate`; running twice for one event is harmless.
  function invalidateCachedFile(file: string, isEdit: boolean): void {
    // The watcher also reports a file as edited that is deleted and created
    // again within 100 ms.
    if (isEdit && !mayMissFile) evictFromModuleCache(file)
    else forgetMissingFiles()

    // Every file event starts a new HMR cycle for compiled styles, before
    // anything can preprocess one (see `compiledStyles`).
    startStyleCycle()

    fileNames.forgetDirectories()
    for (const name of [normalizePath(file), ...fileNames.othersOf(file)]) {
      watchedFiles.delete(name)
      // The file's cached contents are stale, whatever its role now. A
      // template edited while its component fails to compile is not
      // registered as the component's at that moment (the failed transform
      // found no templateUrl), so `handleHotUpdate`'s branches would leave its
      // old contents cached for the component's next transform.
      resourceCache.delete(name)
      // A preprocessor dependency (a Sass partial) has no entry of its own:
      // its contents are cached in each style compiled from it.
      for (const style of styleDepOwners.get(name) ?? []) resourceCache.delete(style)
    }
  }

  // The text of a file that a component is compiled from.
  function readSource(file: string): Promise<string> {
    return watchMode ? readModifiedFile(file) : readFile(file, 'utf-8')
  }

  // The text of a template or stylesheet, for a component.
  async function readResource(file: string): Promise<string> {
    try {
      return await readSource(file)
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === 'ENOENT') fileChanges.addMissing(file)
      throw error
    }
  }

  /**
   * The config for `preprocessCSS` in `environment`: the one that its CSS plugin of Vite was made
   * for, the first that has the plugin (with `builder.sharedPlugins`, all do). For any other, Vite
   * starts Sass once more and never stops it, see `preprocessCSSWith`.
   */
  function styleConfigFor(
    environment: Rolldown.PluginContext['environment'] | undefined,
  ): ResolvedConfig {
    // Tests hand the hooks a partial environment and config.
    const config = environment?.getTopLevelConfig?.() ?? resolvedConfig
    const cssPlugin = cssPluginOf(config)
    return (cssPlugin && styleConfigs.get(cssPlugin)) ?? config
  }

  // Preprocess a component stylesheet (SCSS, Less, PostCSS, ...), reusing the
  // output built earlier in this HMR cycle from the same source text. Throws
  // what `preprocessCSS` throws; failures are not cached.
  async function compileStyle(
    stylePath: string,
    source: string,
    config: ResolvedConfig = resolvedConfig,
  ): Promise<CompiledStyle> {
    const key = normalizePath(stylePath)
    const cached = compiledStyles.get(key)
    if (cached && cached.source === source) return cached
    const cycle = styleCycle
    let styles = rolldownStyles
    if (otherViteStyles) {
      const known = otherViteStyles.get(config)
      styles = known ?? new RolldownStyles()
      if (!known) {
        otherViteStyles.set(config, styles)
        styles.startBuild()
      }
      await styles.loadLike(config)
      config = styles.config!
    }
    // The component is compiled next. Sass can take a second for one file, and
    // may be all that is left to do.
    const compile = async (): Promise<CompiledStyle> => {
      const { code, deps } = await keepModuleCache(() => preprocessCSS(source, stylePath, config))
      return {
        source,
        code: deps ? await rebaseImportedUrls(code, source, stylePath, deps, config) : code,
        deps: deps ? Array.from(deps) : undefined,
      }
    }
    const compiled = await (config === styles.config ? styles.compile(compile) : compile())
    warnOfTailwind(compiled.code, stylePath, config)
    // Builds never start a cycle and `resourceCache` already serves their
    // repeat reads, so only the dev server keeps entries.
    if (watchMode && cycle === styleCycle) compiledStyles.set(key, compiled)
    return compiled
  }

  /**
   * Warns once per file when the CSS of a component still has at-rules of
   * Tailwind CSS. `@tailwindcss/vite`, which the docs of Tailwind name for Vite,
   * gets the stylesheets that are modules of their own only.
   */
  function warnOfTailwind(css: string, stylePath: string, config: ResolvedConfig): void {
    if (!TAILWIND_REGEX.test(css)) return
    const [, atRule] = TAILWIND_REGEX.exec(css.replace(/\/\*[\s\S]*?\*\//g, '')) ?? []
    if (!atRule) return
    // An inline style has the path of its file, with the language after it.
    const file = stylePath.replace(/(\.(?:[cm]?tsx?|html?))\.\w+$/, '$1')
    const key = `${file}\0tailwind`
    if (shared.warnings.has(key)) return
    shared.warnings.add(key)
    // Tests hand the hooks a partial config.
    const logger = config.logger ?? console
    logger.warn(
      `[@oxc-angular/vite] ${file} still has ${atRule} after it was compiled, so browsers ignore ` +
        'that rule. The styles of components do not go through other Vite plugins, such as ' +
        '@tailwindcss/vite. Use the PostCSS plugin of Tailwind CSS instead (@tailwindcss/postcss).',
    )
  }

  /**
   * What the styles of a module are compiled with. `plugin` is the context of
   * the hook that compiles it, if there is one. `imports` makes the module
   * import the URLs of assets in dev, too. `source` is the text of the module.
   */
  function styleContextFor(
    source: string,
    plugin?: Pick<Rolldown.PluginContext, 'resolve' | 'warn' | 'environment'>,
    imports = false,
  ): StyleContext {
    const errors: ReportedError[] = []
    const config = resolvedConfig ? styleConfigFor(plugin?.environment) : rolldownStyles.config
    if (!config) return { errors }
    const { server } = resolvedConfig ?? config
    const root = (resolvedConfig ?? config).root ?? workspaceRoot
    const base = (resolvedConfig ?? config).base ?? '/'
    const isLibrary = pluginOptions.compilationMode === 'partial'
    const importsUrls = !watchMode || imports
    return {
      errors,
      config,
      minify: isLibrary && !pluginOptions.jit ? minifierFor(plugin) : undefined,
      assets: new StyleAssets(
        {
          async resolve(url, importer) {
            const resolved = viteServer?.pluginContainer
              ? await viteServer.pluginContainer.resolveId(url, importer)
              : await plugin?.resolve?.(url, importer, { skipSelf: true })
            return resolved && !resolved.external ? resolved.id : undefined
          },
          urlOf(file) {
            if (!importsUrls) return devUrl(file, { root, base, origin: server?.origin })
            // The linker reads the styles of a library as string literals. And
            // outside Vite, there is no module for the URL of a file.
            return isLibrary || !resolvedConfig ? INLINED : IMPORTED
          },
          // Most apps have the files of `publicDir` at `/`, which is where the URLs lead.
          publicUrlOf:
            !resolvedConfig ||
            isLibrary ||
            (base === '/' && !resolvedConfig.experimental?.renderBuiltUrl)
              ? undefined
              : (path) => {
                  if (!isPublicFile(path, resolvedConfig!)) return undefined
                  return importsUrls
                    ? IMPORTED
                    : encodeURI(`${server?.origin ?? ''}${base}${path.slice(1)}`)
                },
          warn: watchMode ? undefined : (message) => plugin?.warn(message),
        },
        source,
      ),
    }
  }

  /** The CSS of `stylePath` for the compiler, and the files of its `url()`s, see `StyleAssets`. */
  async function finishStyle(
    css: string,
    stylePath: string,
    { minify, assets }: StyleContext,
  ): Promise<{ css: string; files: Iterable<string> }> {
    // Before its URLs become data URLs, which the minifier would have to read.
    const minified = minify?.(css) ?? css
    return assets ? assets.rewrite(minified, stylePath) : { css: minified, files: [] }
  }

  /**
   * Compiles inline styles of the component file `id` like stylesheets next to
   * it. Like the Angular CLI, `<style>` elements of an external template are
   * always CSS. The CSS of one that fails is empty, and `context` has its error.
   */
  async function processInlineStyles(
    id: string,
    styles: InlineStyle[],
    context: StyleContext,
  ): Promise<InlineStyles> {
    const processed: ProcessedStyle[] = []
    const deps = new Set<string>()
    let changed = false
    for (const { source, templateUrl } of styles) {
      // The same style can be in several components.
      if (findStyle(processed, { source, templateUrl })) continue
      const file = templateUrl ? resourcePath(dirname(id), templateUrl) : id
      const stylePath = `${file}.${templateUrl ? 'css' : pluginOptions.inlineStylesExtension}`
      let css = ''
      try {
        const compiled = await compileStyle(stylePath, source, context.config)
        for (const dep of compiled.deps ?? []) deps.add(dep)
        const finished = await finishStyle(compiled.code, stylePath, context)
        for (const file of finished.files) deps.add(file)
        css = finished.css
      } catch (e) {
        mayMissFile = true
        const error = styleError(e, stylePath, file)
        if (error.loc) deps.add(error.loc.file)
        context.errors.push(error)
      }
      if (css !== source) changed = true
      processed.push({ source, templateUrl, css })
    }
    return { processed, changed, deps }
  }

  // The files with inline styles so far, and the ones where preprocessing
  // changed them: such a file is compiled a second time, unless the styles were
  // read and preprocessed before the first. To read them is a sixth of a
  // compile, too much for files whose styles stay the same.
  let inlineStyleFiles = 0
  let changedInlineStyleFiles = 0
  const expectsChangedInlineStyles = () =>
    pluginOptions.inlineStylesExtension !== 'css' || changedInlineStyleFiles * 5 > inlineStyleFiles

  /**
   * The inline styles `sources` of the component file `id` for its first compile, or nothing when
   * one has an error: that is reported if the compiler lists the style after that, not for a class
   * that it doesn't compile.
   */
  async function expectedInlineStyles(id: string, sources: string[], context: StyleContext) {
    if (sources.length === 0) return undefined
    const errors: ReportedError[] = []
    const styles = sources.map((source) => ({ source }))
    const inline = await processInlineStyles(id, styles, { ...context, errors })
    return errors.length === 0 ? inline : undefined
  }

  /**
   * The name the preprocessor dependencies of the inline styles of a component
   * file are registered under, in place of a stylesheet's path.
   */
  const inlineStylesKey = (id: string) => `${normalizePath(id)}${INLINE_STYLES}`
  const INLINE_STYLES = '?inline-styles'

  // Dispatch HMR to the component file `owner` when one of `deps`, the
  // preprocessor dependencies of its inline styles, changes.
  function ownInlineStyles(owner: string, deps: Iterable<string>): void {
    const key = inlineStylesKey(owner)
    ownResource(key, owner)
    addOwner(styleComponentOwners, key, owner)
    for (const dep of deps) watchFile(dep)
  }

  // The same for what an update of a component found, which may not be all: the
  // dependencies that are known stay.
  function addInlineStyleDeps(owner: string, deps: Iterable<string>): void {
    const key = inlineStylesKey(owner)
    registerStyleDeps(key, new Set([...(styleDepsCache.get(key) ?? []), ...deps]))
    ownInlineStyles(owner, deps)
  }

  // Re-read and re-preprocess a style file so its dependency registration in
  // `styleDepsCache`/`styleDepOwners` reflects the current `@use`/`@import`
  // set. Without this, a partial added or switched via HMR would never be
  // registered, and edits to it would not dispatch component updates until a
  // full reload or another component transform. Best-effort: on unreadable or
  // transiently-empty files (truncate phase of an atomic write) the previous
  // registration is kept.
  //
  // Returns the CSS as the components have it (see `LiveComponent`), or
  // `undefined` when it has an error.
  async function refreshStyleDeps(stylePath: string): Promise<string | undefined> {
    if (!resolvedConfig) return
    let content: string
    try {
      content = await readSource(stylePath)
    } catch {
      return
    }
    if (!content.trim()) return content
    // Whatever compiles the component next reports the error.
    return (await compileComponentStyle(stylePath, content, styleContextFor(''))).css
  }

  // Very many files that a stylesheet is compiled from can change at once.
  const styleRefreshes = new SharedRuns<string | undefined>()
  const inlineStyleRefreshes = new SharedRuns<(live: LiveComponent | undefined) => boolean>()

  // The same for `stylePath`, a normalized path or `inlineStylesKey`, that a
  // changed file is a dependency of. If that switched a nested `@use`/`@import`,
  // the newly loaded file must be tracked, too. Returns whether the CSS of a
  // component is another one now, or has an error.
  async function refreshStyle(
    stylePath: string,
  ): Promise<(live: LiveComponent | undefined) => boolean> {
    resourceCache.delete(stylePath)
    if (stylePath.endsWith(INLINE_STYLES)) {
      const file = stylePath.slice(0, -INLINE_STYLES.length)
      return inlineStyleRefreshes.run(file, () => refreshInlineStyles(file))
    }
    const css = await styleRefreshes.run(stylePath, () => refreshStyleDeps(stylePath))
    return (live) => css === undefined || live?.resources.get(stylePath) !== css
  }

  // The same for the inline styles that the pages have of the components in
  // `file`.
  async function refreshInlineStyles(
    file: string,
  ): Promise<(live: LiveComponent | undefined) => boolean> {
    const styles = [...(componentsByFile.get(file) ?? [])].flatMap(
      (className) => liveComponents.get(`${file}@${className}`)?.inlineStyles ?? [],
    )
    const context = styleContextFor('')
    const { processed, deps } = await processInlineStyles(file, styles, context)
    addInlineStyleDeps(file, deps)
    if (context.errors.length > 0) return () => true
    return (live) =>
      !live || live.inlineStyles.some((style) => findStyle(processed, style)?.css !== style.css)
  }

  // Compile the stylesheet of a component for an update, and register what it
  // is built from: an edit can add files, which may lie outside the dev-server
  // root, and so can the creation of one that was missing.
  async function compileComponentStyle(
    stylePath: string,
    source: string,
    context: StyleContext,
  ): Promise<{ css: string } | { css?: undefined; error: ReportedError }> {
    try {
      const processed = resolvedConfig && (await compileStyle(stylePath, source))
      const { css, files } = await finishStyle(processed?.code ?? source, stylePath, context)
      const deps = [...(processed?.deps ?? []), ...files]
      registerStyleDeps(stylePath, deps)
      if (watchMode && viteServer) for (const dep of deps) watchFile(dep)
      return { css }
    } catch (e) {
      mayMissFile = true
      const error = styleError(e, stylePath)
      registerFailedStyle(stylePath, error)
      return { error }
    }
  }

  // The partial with an error may have never compiled: watch it, too, so that
  // fixing it compiles the components again.
  function registerFailedStyle(stylePath: string, { loc }: ReportedError): void {
    const known = styleDepsCache.get(normalizePath(stylePath)) ?? []
    registerStyleDeps(stylePath, loc ? [...known, loc.file] : known)
    if (watchMode && loc) watchFile(loc.file)
  }

  // Build again (`vite build --watch`) when one of `files` that is missing is
  // created. The bundler does not watch a file that does not exist, but tells
  // about new files in a directory.
  function watchForMissing(
    files: string[],
    plugin: Pick<Rolldown.PluginContext, 'addWatchFile'>,
  ): void {
    if (watchMode || !(resolvedConfig?.build?.watch || rolldownBuild?.watch)) return
    for (const file of files) {
      if (existsSync(file)) continue
      let dir = dirname(file)
      while (!existsSync(dir) && dir !== dirname(dir)) dir = dirname(dir)
      plugin.addWatchFile(fileNames.add(dir))
    }
  }

  const templatePaths = (file: string, { templateUrls }: ResourceUrls) =>
    templateUrls.map((url) => normalizePath(resourcePath(dirname(file), url)))
  const stylePaths = (file: string, { styleUrls }: ResourceUrls) =>
    styleUrls.map((url) => normalizePath(resourcePath(dirname(file), url)))

  /**
   * Registers the resources that an update found in the source of a component, the way
   * `transform` registers its dependencies: owner maps for `handleHotUpdate`, and the watcher.
   * An edit can add, replace and remove a `templateUrl`, a `styleUrl` and a stylesheet `<link>`,
   * and the endpoint is all that runs for it.
   *
   * An update that failed may not have found them all: nothing is removed.
   */
  function updateResourceUrls(
    file: string,
    className: string,
    urls: ResourceUrls,
    hasFailed: boolean,
  ): void {
    const componentId = `${file}@${className}`
    const known = hmrResourceUrls.get(componentId) ?? { templateUrls: [], styleUrls: [] }
    const merge = (before: string[], now: string[]) =>
      hasFailed ? [...new Set([...before, ...now])] : now
    hmrResourceUrls.set(componentId, {
      templateUrls: merge(known.templateUrls, urls.templateUrls),
      styleUrls: merge(known.styleUrls, urls.styleUrls),
    })
    if (!watchMode || !viteServer) return
    for (const url of urls.templateUrls) {
      if (known.templateUrls.includes(url)) continue
      const templatePath = resourcePath(dirname(file), url)
      const normalizedTemplatePath = normalizePath(templatePath)
      directTemplateUrls.add(normalizedTemplatePath)
      ownResource(normalizedTemplatePath, file)
      addOwner(templateComponentOwners, normalizedTemplatePath, file)
      watchFile(templatePath)
    }
    for (const url of urls.styleUrls) {
      if (known.styleUrls.includes(url)) continue
      const stylePath = resourcePath(dirname(file), url)
      const normalizedStylePath = normalizePath(stylePath)
      directStyleUrls.add(normalizedStylePath)
      ownResource(normalizedStylePath, file)
      addOwner(styleComponentOwners, normalizedStylePath, file)
      watchFile(stylePath)
    }
    if (hasFailed) return

    const used = [...(componentsByFile.get(file) ?? [])].map((name) =>
      hmrResourceUrls.get(`${file}@${name}`),
    )
    const templates = new Set(used.flatMap((of) => (of ? templatePaths(file, of) : [])))
    const styles = new Set(used.flatMap((of) => (of ? stylePaths(file, of) : [])))
    const unused = [
      ...templatePaths(file, known).filter((path) => !templates.has(path)),
      ...stylePaths(file, known).filter((path) => !styles.has(path)),
    ]
    for (const path of unused) {
      if (!templates.has(path)) removeOwner(templateComponentOwners, path, file)
      if (!styles.has(path)) removeOwner(styleComponentOwners, path, file)
      if (templates.has(path) || styles.has(path)) continue
      componentResources.get(file)?.delete(path)
      // Vite has the template as an import of the component until that is transformed again, and
      // would reload the page for it.
      for (const mod of viteServer.moduleGraph?.getModulesByFile(path) ?? []) {
        if (isModuleForFile(mod, path)) markModuleSelfAccepting(mod)
      }
    }
  }

  // Component IDs (`filePath@ClassName`) queued for HMR delivery, with the
  // timestamp the page was told. Populated by `handleHotUpdate` when an external
  // resource or inline template/style change is detected, and consumed by the
  // `@ng/component` HTTP endpoint, which reads it to decide whether to serve the
  // update module or an empty response.
  const pendingHmrUpdates = new Map<string, number>()

  // The last update of each component that was consumed. Every open page asks for
  // it, with the timestamp it was told (one that loads the component asks with
  // the current time).
  const servedHmrUpdates = new Map<string, ServedUpdate>()
  let lastTimestamp = 0

  function dropUpdate(componentId: string): void {
    pendingHmrUpdates.delete(componentId)
    servedHmrUpdates.delete(componentId)
  }

  /**
   * The pages are reloaded as more than the templates and styles of the components in `files` has
   * changed. An update from before that would bring back the components as they were.
   */
  function dropUpdatesOf(files: Iterable<string>): void {
    for (const file of files) {
      for (const className of componentsByFile.get(file) ?? []) {
        dropUpdate(`${file}@${className}`)
        liveComponents.delete(`${file}@${className}`)
      }
    }
  }

  // The error of each component whose last update failed. The page keeps the
  // component as it was and shows the error, like that of the Angular CLI.
  const updateErrors = new Map<string, ErrorPayload>()
  // The components that have an error at each place.
  const updateErrorPlaces = new Map<string, Set<string>>()
  let showsUpdateError = false

  const placeOf = ({ err }: ErrorPayload) => (err.loc ? JSON.stringify(err.loc) : err.message)

  function dropUpdateError(componentId: string): void {
    const payload = updateErrors.get(componentId)
    if (!payload) return
    updateErrors.delete(componentId)
    removeOwner(updateErrorPlaces, placeOf(payload), componentId)
  }

  // Show the errors of the update of a component, unless another one with an
  // error at the same place (of a shared stylesheet) did.
  function failUpdate(server: ViteDevServer, componentId: string, errors: ReportedError[]): void {
    const payload = overlayError(errors, '@oxc-angular/vite')
    const { message, frame } = payload.err
    const place = placeOf(payload)
    const isShown = updateErrorPlaces.has(place)
    dropUpdateError(componentId)
    updateErrors.set(componentId, payload)
    addOwner(updateErrorPlaces, place, componentId)
    if (isShown) return
    showsUpdateError = true
    const text = [`[Angular HMR] Failed to update ${componentId}: ${message}`, frame]
    const logger = resolvedConfig?.logger ?? console
    logger.error(text.filter(Boolean).join('\n'))
    server.ws.send(payload)
  }

  // Remove the error of an update that failed before from the page. An update
  // of Vite may have removed that of another component, which it still has.
  function clearUpdateError(server: ViteDevServer, componentId: string): void {
    dropUpdateError(componentId)
    if (!showsUpdateError) return
    const [remaining] = updateErrors.values()
    showsUpdateError = remaining !== undefined
    server.ws.send(remaining ?? { type: 'update', updates: [] })
  }

  // The id that each component (`filePath@ClassName`) has in its HMR code, and the
  // component of each id: like ngtsc's, it has the file relative to `rootDirs`.
  const hmrIds = new Map<string, string>()
  const componentOfHmrId = new Map<string, string>()

  // The HMR fingerprint of each component .ts file: a hash of its source with
  // the compiled components' templates and styles left out
  // (`TransformResult.hmrFingerprint`). If the fingerprint is the same before
  // and after a save, only those changed and we can dispatch HMR updates
  // instead of a full reload.
  const componentFingerprintCache = new Map<string, string>()

  // The resource URLs (as written) each component (`filePath@ClassName`)
  // needs, as its last transform or update found them. The `@ng/component`
  // endpoint reads them before it compiles, so an update needs one compile
  // instead of a first one that only learns which files to read. They also tell
  // which components of a file an edited resource is of.
  const hmrResourceUrls = new Map<string, ResourceUrls>()

  // What the open pages have of each component (`filePath@ClassName`): from its
  // last transform, or the last update that was served. An edit only updates the
  // components it changes something of. `ɵɵreplaceMetadata` compares nothing: it
  // creates the views of the component again, and all in them loses its state.
  const liveComponents = new Map<string, LiveComponent>()

  /** What `component` has of its `resources`, as `file` was compiled with them. */
  function resourceTexts(
    file: string,
    urls: ResourceUrls,
    { templates, styles }: PlainResources,
  ): Map<string, string | undefined> {
    const templateTexts = urls.templateUrls.map((url) => templates[url])
    const styleTexts = urls.styleUrls.map((url) => styles[url]?.join(''))
    return new Map([
      ...templatePaths(file, urls).map((path, index) => [path, templateTexts[index]] as const),
      ...stylePaths(file, urls).map((path, index) => [path, styleTexts[index]] as const),
    ])
  }

  // What the pages have when some have `live` of a component and others `added`,
  // and whether that is the same.
  function mergeContent(
    live: ComponentContent | undefined,
    added: ComponentContent,
  ): { merged: ComponentContent; isSame: boolean } {
    if (!live) return { merged: added, isSame: true }
    let isSame = true
    const ofBoth = (known: string | undefined, text: string | undefined) => {
      if (known === text) return text
      isSame = false
      return undefined
    }
    const merged: ComponentContent = {
      fingerprint: ofBoth(live.fingerprint, added.fingerprint),
      resources: new Map(
        [...added.resources].map(([path, text]) => [path, ofBoth(live.resources.get(path), text)]),
      ),
      inlineStyles: added.inlineStyles.map((style) => {
        const known = findStyle(live.inlineStyles, style)
        return known ? { ...style, css: ofBoth(known.css, style.css) } : style
      }),
    }
    return { merged, isSame }
  }

  // The timestamp of the last update of a component that the pages were told of.
  const updateOf = (componentId: string): number =>
    pendingHmrUpdates.get(componentId) ?? servedHmrUpdates.get(componentId)?.timestamp ?? 0

  // Angular Ivy `.d.ts` static member declarations collected across the build,
  // keyed by module id. Populated during `transform` in `compilationMode:
  // 'partial'` (library) builds and consumed by `dtsPlugin`, which adds each
  // module's members only to that module's own declaration file.
  //
  // Keyed by module (not class name) so `vite build --watch` rebuilds can evict
  // a module's prior declarations before re-transforming it. Otherwise removing
  // a decorator — which makes the quick decorator check early-return, skipping
  // the transform entirely — would leave the old `ɵfac`/`ɵcmp` entries in place
  // and `dtsPlugin` would re-inject Ivy metadata into a now-plain class.
  const collectedDtsDeclarations = new Map<
    string,
    Array<{
      className: string
      members: string
      namespaceImports: Record<string, string>
    }>
  >()
  // Every TS module `transform` saw in a library build: the candidates
  // `dtsPlugin` matches declaration files to, when `getModuleIds` is missing.
  const transformedTsIds = new Set<string>()

  function minifyOptionsFor(context?: {
    environment?: { config?: { build?: ResolvedConfig['build'] } }
    outputOptions?: Rolldown.OutputOptions
  }): Pick<
    TransformOptions,
    | 'minifyComponentStyles'
    | 'componentStyleTargets'
    | 'componentStyleInclude'
    | 'componentStyleExclude'
  > {
    const config = resolvedConfig ?? rolldownStyles.config
    const build = context?.environment?.config?.build ?? config?.build
    // ng-packagr minifies the styles of a library, but not its code, which is what the option of
    // Rolldown is about.
    const isLibrary = rolldownBuild && pluginOptions.compilationMode === 'partial'
    const { minifyComponentStyles: option = 'auto' } = options
    const minifyComponentStyles = resolveMinifyComponentStyles(
      option === 'auto' && isLibrary ? true : option,
      !watchMode,
      inlineBuild,
      // Each output of a bundle is a build of its own, which may run at the same time. The context
      // of Rolldown has the options of the right one, but not in its types.
      context?.outputOptions ? context.outputOptions.minify : outputMinify,
      build,
    )
    if (!minifyComponentStyles) return { minifyComponentStyles }
    // As Vite minifies its own CSS.
    const { include, exclude } = config?.css?.lightningcss ?? {}
    return {
      minifyComponentStyles,
      componentStyleTargets: styleTargets(build?.cssTarget),
      componentStyleInclude: include,
      componentStyleExclude: exclude,
    }
  }

  /** Minifies a style that the compiler doesn't write into a component, if it is to be minified. */
  function minifierFor(
    context: Parameters<typeof minifyOptionsFor>[0],
  ): ((css: string) => string) | undefined {
    const options = minifyOptionsFor(context)
    if (!options.minifyComponentStyles) return undefined
    const { componentStyleTargets, componentStyleInclude, componentStyleExclude } = options
    return (css) =>
      minifyComponentStyle(css, componentStyleTargets, componentStyleInclude, componentStyleExclude)
  }

  /**
   * Whether the components list the directives and pipes that their templates use, as with
   * `ng build`, so that the bundle has no others: in a build of an app that compiles nothing at run
   * time. Else, the runtime finds them in what the NgModules export. Storybook makes components in
   * the browser. The compiler reads the templates of the components that an NgModule declares, and
   * does not know what `templateTransform` makes of them.
   */
  function hasStaticDependencies(): boolean {
    if (watchMode || pluginOptions.jit || pluginOptions.compilationMode === 'partial') return false
    if (options.templateTransform) return false
    if (!resolvedConfig) return rolldownBuild !== undefined
    const { define, plugins } = resolvedConfig
    return (
      String(define?.['ngJitMode']) === 'false' &&
      !plugins?.some(({ name }) => name.startsWith('storybook:'))
    )
  }

  /**
   * The options `transform` compiles `id` with. The `@ng/component`
   * endpoint compiles updates with the same ones.
   */
  function transformOptionsFor(
    id: string,
    isSSR: boolean,
    context?: Parameters<typeof minifyOptionsFor>[0] & Parameters<typeof readsSourcemap>[0],
  ): TransformOptions {
    return {
      sourcemap: pluginOptions.sourceMap && readsSourcemap(context ?? {}),
      jit: pluginOptions.jit,
      // Disable HMR for SSR transforms. SSR bundles must not contain HMR
      // initialization code that dynamically imports @ng/component virtual
      // modules, as those are served via HTTP middleware only. This matches
      // Angular's official behavior where _enableHmr is only set for browser
      // bundles (see @angular/build application-code-bundle.js).
      //
      // Also disable it when Vite's `server.hmr` is `false`: Vite then never
      // calls `handleHotUpdate`, so no update can arrive. Vitest sets it for
      // every run, and in jsdom/happy-dom the initializer's `@ng/component`
      // import has no middleware to answer it, so it fails the run.
      hmr: pluginOptions.liveReload && watchMode && !isSSR && resolvedConfig?.server?.hmr !== false,
      // The plugin reads only the keys of `templateUpdates`. Update modules
      // are compiled on request.
      hmrTemplateCode: false,
      angularVersion: pluginOptions.angularVersion,
      ...minifyOptionsFor(context),
      emitClassMetadata: pluginOptions.emitClassMetadata,
      // Of two files that import each other, the first one to run can name a class of the other.
      lazyClassReferences: !hasStaticDependencies(),
      compilationMode: pluginOptions.compilationMode,
      ...compilerOptions,
      ...templateCheckOptions,
      rootDirs: outputRootDirs(),
      useCaseSensitiveFileNames: useCaseSensitiveFileNames(),
      // Evaluate decorator metadata imported from other files the way
      // ngtsc's program-wide checker does (`inputs: INPUTS`, `@Input(OPTS)`,
      // `templateUrl: TEMPLATE_URL`). Read files land in
      // `result.dependencies`, tracked by `transform`.
      resolveImportedValues: true,
      staticDependencies: hasStaticDependencies(),
      baseDir: dirname(id),
      // For `paths` aliases, `baseUrl`, `customConditions` and the
      // `Iterator` lib: also without the plugin's `tsconfig` option.
      tsconfigPath: compilerTsconfigPath(),
      // What `resolveId` replaces, so values the compiler reads from other
      // files come from the same files as the bundled code.
      fileReplacements: replacementsPlugin?.compilerReplacements(),
    }
  }

  /**
   * Resolve external template/style URLs and read their contents.
   *
   * `transformOptions` are the ones the file is transformed with, so the URLs
   * are read as the transform will look them up (a `templateUrl` held in a
   * `const` imported from another file, say).
   *
   * `inlineStyles` are the ones written in the file, `withStyles` only.
   */
  async function resolveResources(
    code: string,
    id: string,
    transformOptions: TransformOptions,
    context: StyleContext,
    withStyles: boolean,
  ): Promise<{
    resources: ResolvedResources
    dependencies: string[]
    inlineStyles: string[]
  }> {
    const { templateUrls, styleUrls, inlineStyles } = await withModuleCache((modules) =>
      extractComponentUrls(code, id, transformOptions, modules, withStyles),
    )
    const dir = dirname(id)
    const { resources, dependencies } = emptyResources()
    const { templates, styles } = plainResources(resources)

    // Resolve templates
    for (const templateUrl of templateUrls) {
      const templatePath = resourcePath(dir, templateUrl)
      dependencies.push(templatePath)

      const normalizedTemplatePath = normalizePath(templatePath)
      // Register as a direct template regardless of read outcome, mirroring
      // `directStyleUrls`: ownership is by role, not extension.
      directTemplateUrls.add(normalizedTemplatePath)
      const cycle = styleCycle
      let content = resourceCache.get(normalizedTemplatePath)
      if (!content) {
        try {
          content = await readResource(templatePath)
          if (options.templateTransform) {
            content = options.templateTransform(content, templatePath)
          }
          if (cycle === styleCycle) resourceCache.set(normalizedTemplatePath, content)
        } catch {
          console.warn(`Failed to read template: ${templatePath}`)
          continue
        }
      }
      templates[templateUrl] = content
    }

    // Resolve styles
    for (const styleUrl of styleUrls) {
      await resolveStyle(dir, styleUrl, styles, dependencies, context)
    }

    return { resources, dependencies, inlineStyles }
  }

  /**
   * Read and preprocess one component stylesheet into `styles[styleUrl]`,
   * resolving `styleUrl` against `dir` (the component file's directory).
   * Serves decorator `styleUrl(s)` and template stylesheet `<link>`s alike:
   * both are direct styles of the component, for the cache, the watcher and
   * HMR. Returns whether the stylesheet could be read. One that fails to
   * compile is empty, and `context` has its error.
   */
  async function resolveStyle(
    dir: string,
    styleUrl: string,
    styles: Record<string, string[]>,
    dependencies: string[],
    context: StyleContext,
  ): Promise<boolean> {
    const stylePath = resourcePath(dir, styleUrl)
    const normalizedStylePath = normalizePath(stylePath)
    // Register as a direct style regardless of preprocessing outcome, so the
    // HMR refresh still runs for styles that initially failed to compile.
    directStyleUrls.add(normalizedStylePath)
    dependencies.push(stylePath)

    // Not cached if a file changes in the meantime, see `compileStyle`.
    const cycle = styleCycle
    let content = resourceCache.get(normalizedStylePath)
    if (!content) {
      try {
        content = await readResource(stylePath)
        // Preprocess styles (SCSS, Less, etc.)
        if (context.config) {
          try {
            const processed = await compileStyle(stylePath, content, context.config)
            content = processed.code
            registerStyleDeps(stylePath, processed.deps)
          } catch (e) {
            // Not cached.
            const error = styleError(e, stylePath)
            context.errors.push(error)
            registerFailedStyle(stylePath, error)
            styles[styleUrl] = ['']
            return true
          }
        }
        if (cycle === styleCycle) resourceCache.set(normalizedStylePath, content)
      } catch {
        console.warn(`Failed to read style: ${stylePath}`)
        return false
      }
    }

    const { css, files } = await finishStyle(content, stylePath, context)
    styles[styleUrl] = [css]
    // The output is another one when one of these changes, as when a partial does.
    for (const file of files) addStyleDep(stylePath, file)

    // Watch each transitive dep (it may resolve outside the dev-server
    // root, e.g. a shared monorepo package). It is found by `styleDepOwners`.
    for (const dep of styleDepsCache.get(normalizedStylePath) ?? []) {
      if (dep === normalizedStylePath) continue
      if (watchMode && viteServer) watchFile(dep)
    }
    return true
  }

  /** What `combineErrors` needs for an error of the module `id`. */
  const errorModule = (id: string) => (watchMode ? undefined : id)

  // The templates and styles of JIT mode that could not be loaded. Vite knows no
  // module for the files that have the error or are missing, and an edit of these
  // would leave the page with the error.
  const failedJitResources = new Set<string>()

  // The modules of JIT mode have their files watched by the names in the code.
  function watchOnDisk(plugin: Rolldown.PluginContext, files: string[]): void {
    for (const file of files) {
      const name = fileNames.add(file)
      if (name === file) continue
      if (watchMode) watchFile(file)
      else plugin.addWatchFile(name)
    }
  }

  function failJitResource(plugin: Rolldown.PluginContext, id: string, files: string[]): void {
    if (!watchMode) return watchOnDisk(plugin, files)
    failedJitResources.add(id)
    setJitResourceFiles(id, files)
    for (const file of files) watchFile(file)
  }

  /** Whether an edit of `file`, or its creation, may fix an error of a JIT resource in the page. */
  function mayFixJitResource(file: string, isNew: boolean, server: ViteDevServer): boolean {
    if (failedJitResources.size === 0) return false
    const { moduleGraph } = server.environments.client
    // A new file may be the partial that a stylesheet could not find.
    const ids = isNew ? failedJitResources : (jitResourceReaders.get(normalizePath(file)) ?? [])
    return [...ids].some(
      // The component may not use it any more.
      (id) => failedJitResources.has(id) && moduleGraph.getModuleById(id)?.importers.size,
    )
  }

  function checkJitTemplate(plugin: Rolldown.PluginContext, id: string, path: string): void {
    failedJitResources.delete(id)
    if (existsSync(path)) return watchOnDisk(plugin, [path])
    failJitResource(plugin, id, [path])
    watchForMissing([path], plugin)
    plugin.error(`Failed to read template: ${path}`)
  }

  /**
   * The module `id` of a component stylesheet in JIT mode: `stylePath`, or an
   * inline style that is compiled as if it were in that file.
   */
  async function loadJitStyle(
    plugin: Rolldown.PluginContext,
    id: string,
    stylePath: string,
    inline: { source: string; file: string } | undefined,
  ): Promise<string> {
    failedJitResources.delete(id)
    const ownFile = inline?.file ?? stylePath
    let source = inline?.source
    const styleDeps: string[] = []
    if (source === undefined) {
      plugin.addWatchFile(stylePath)
      source = await readSource(stylePath).catch(() => {
        failJitResource(plugin, id, [stylePath])
        watchForMissing([stylePath], plugin)
        plugin.error(`Failed to read style: ${stylePath}`)
      })
    }
    if (rolldownBuild) await rolldownStyles.load(workspaceRoot)
    const context = styleContextFor(source, plugin, true)
    let compiled = source
    if (context.config) {
      try {
        const { code, deps } = await compileStyle(stylePath, source, context.config)
        styleDeps.push(...(deps ?? []))
        compiled = code
      } catch (e) {
        const error = styleError(e, stylePath, inline?.file)
        if (error.loc) plugin.addWatchFile(error.loc.file)
        failJitResource(plugin, id, [ownFile, ...(error.loc ? [error.loc.file] : [])])
        plugin.error(combineErrors([error], errorModule(''))!)
      }
    }
    const { css, files } = await finishStyle(compiled, stylePath, {
      ...context,
      minify: minifierFor(plugin),
    })
    styleDeps.push(...files)
    for (const file of styleDeps) plugin.addWatchFile(file)
    setJitResourceFiles(id, [ownFile, ...styleDeps])
    watchOnDisk(plugin, [ownFile, ...styleDeps])
    const code = `export default ${JSON.stringify(css)};`
    return context.assets?.apply(code) ?? code
  }

  /**
   * What `resolveResources` returns for a file with no external template or
   * stylesheet.
   */
  function emptyResources(): {
    resources: ResolvedResources
    dependencies: string[]
    inlineStyles: string[]
  } {
    const plain: PlainResources = {
      templates: {},
      styles: {},
      // Asks for the inline styles, to compile them.
      processedStyles:
        (resolvedConfig ?? rolldownStyles.config) && !pluginOptions.jit ? [] : undefined,
    }
    return { resources: plain as unknown as ResolvedResources, dependencies: [], inlineStyles: [] }
  }

  /**
   * The app's tsconfig, as an absolute path: the plugin's `tsconfig`, else
   * Vite's `tsconfig` (Vite 8.3+, from Vite's root), else the
   * `tsconfig.json` in Vite's root (the one Vite strips TypeScript with
   * there) when that file exists. The compiler reads module aliases from it,
   * and its `angularCompilerOptions` are used. Without a resolved Vite
   * config (plain Rolldown, tsdown), Rolldown's `tsconfig` stands for Vite's,
   * and `workspaceRoot` for the root.
   */
  function appTsconfigPath(config: ResolvedConfig | undefined): string | undefined {
    if (options.tsconfig) return resolve(rolldownBuild?.cwd ?? '.', options.tsconfig)
    if (rolldownBuild?.tsconfig) return rolldownBuild.tsconfig
    // Tests hand the hooks a partial config.
    const root = config?.root ?? workspaceRoot
    if (typeof config?.tsconfig === 'string') return resolve(root, config.tsconfig)
    const rootTsconfig = join(root, 'tsconfig.json')
    return statSync(rootTsconfig, { throwIfNoEntry: false })?.isFile() ? rootTsconfig : undefined
  }

  /**
   * Vite names a module by its own `tsconfig` if the `paths` of that lead to it, and by the root if a
   * relative import does. `config` made the `tsconfig` from the working directory, which can be typed
   * in another case than the root has: such a file would be two modules.
   */
  function nameTsconfigByRoot(config: { tsconfig?: string }): void {
    const { tsconfig } = config
    if (!tsconfig || !options.tsconfig || tsconfig !== normalizePath(resolve(options.tsconfig)))
      return
    const real = normalizePath(realPathOrSelf(tsconfig))
    const name = rootNames?.byRoot(real) ?? real
    // Else one of them is behind a link, and `paths` can lead to other files from there.
    if (name.toLowerCase() === tsconfig.toLowerCase()) config.tsconfig = name
  }

  // `appTsconfigPath` for the config it was last found with: once per
  // build or dev server start, not once per transform. Not kept when none
  // was found: a root `tsconfig.json` created later is used from the next
  // transform (until then, one stat per transform).
  let compilerTsconfig: { config: ResolvedConfig | undefined; path: string } | undefined
  function compilerTsconfigPath(): string | undefined {
    if (!compilerTsconfig || compilerTsconfig.config !== resolvedConfig) {
      const path = appTsconfigPath(resolvedConfig)
      compilerTsconfig = path === undefined ? undefined : { config: resolvedConfig, path }
    }
    return compilerTsconfig?.path
  }

  /**
   * The `options` hook outside Vite: what the plugin otherwise reads from Vite's
   * config. `workspaceRoot`, by default the `cwd` of Rolldown, stands for Vite's
   * root.
   */
  function startRolldownBuild(
    inputOptions: Rolldown.InputOptions,
    watch: boolean,
  ): Rolldown.InputOptions | undefined {
    const cwd = resolve(inputOptions.cwd ?? '.')
    const tsconfig =
      typeof inputOptions.tsconfig === 'string' ? resolve(cwd, inputOptions.tsconfig) : undefined
    rolldownBuild = { cwd, tsconfig, watch }
    if (options.workspaceRoot === undefined && cwd !== workspaceRoot) {
      workspaceRoot = cwd
      rootDirs = undefined
      addFileReplacements()
    }
    rolldownStyles = shared.rolldownStyles.get(workspaceRoot) ?? rolldownStyles
    shared.rolldownStyles.set(workspaceRoot, rolldownStyles)
    pluginOptions.angularVersion = angularVersionFor(workspaceRoot) ?? angularVersionFor(cwd)
    // What strips TypeScript, as in Vite (see `config`).
    if (options.tsconfig && !tsconfig) {
      return { ...inputOptions, tsconfig: resolve(cwd, options.tsconfig) }
    }
    return undefined
  }

  /** Where `checkAngularVersion` and `readTsconfigOptions` report to: Vite's config, or like it. */
  type CheckedConfig = Pick<ResolvedConfig, 'command'> & {
    inlineConfig?: object
    logger?: { warn: (message: string) => void; error: (message: string) => void }
  }

  // The checks outside Vite. Once for a library, not in each build of a format of tsdown.
  function checkRolldownBuild(plugin: Rolldown.PluginContext): void {
    const warn = (message: string) => {
      // Its main pass has said it.
      if (tsdownCjsDtsPass) return
      const key = `${workspaceRoot}\0${message}`
      if (shared.warnings.has(key)) return
      shared.warnings.add(key)
      plugin.warn(message)
    }
    const config: CheckedConfig = { command: 'build', logger: { warn, error: warn } }
    checkAngularVersion(config, workspaceRoot)
    readTsconfigOptions(config, appTsconfigPath(undefined))
  }

  /**
   * Warn when Angular is too old or not the version that the option says, and
   * when the declarations of a library have a version of Angular that was not
   * found: the linker of an app reads its defaults from it, such as OnPush.
   */
  function checkAngularVersion(
    { command, logger = console, inlineConfig = {} }: CheckedConfig,
    root: string,
  ): void {
    const { compilationMode, angularVersion } = pluginOptions
    const warnings: string[] = []
    const text = ({ major, minor, patch }: AngularVersion) => `${major}.${minor}.${patch}`
    // Most likely it is left over from an update. The linker would tell to update Angular.
    const installed = options.angularVersion && installedAngularVersion(root)
    if (
      installed &&
      angularVersion &&
      (installed.major !== angularVersion.major || installed.minor !== angularVersion.minor)
    ) {
      warnings.push(
        `the option angularVersion is ${text(angularVersion)}, but Angular ${text(installed)} is ` +
          'installed. Remove the option from angular() in the Vite config: the plugin then takes ' +
          'the version that is installed.',
      )
    }
    if (angularVersion && angularVersion.major < 19) {
      warnings.push(
        `Angular ${text(angularVersion)} is not supported: the plugin is for ` +
          'Angular 19 and later. With an older version, the app may show nothing.',
      )
    }
    if (warnings.length > 0) {
      if (previewOnly || warnedOfVersion.has(inlineConfig)) return
      warnedOfVersion.add(inlineConfig)
      for (const warning of warnings) logger.warn(`[@oxc-angular/vite] ${warning}`)
    }
    if (compilationMode !== 'partial' || command === 'serve' || angularVersion) return
    logger.warn(
      `[@oxc-angular/vite] No version of @angular/core was found in ${root}, so the library says ` +
        `that the latest version the plugin knows compiled it. Apps read defaults from that ` +
        `version, such as the change detection strategy. Install @angular/core there, or pass ` +
        `the version as \`angularVersion\` to angular().`,
    )
  }

  /**
   * Take the `angularCompilerOptions` of the tsconfig that `angular()` does not
   * set, and report what ngtsc does for the options themselves: a build fails,
   * a dev server goes on, like `ng serve`. And warn when both set an option, to
   * other values: the output (or its errors) then differs from `ng build`'s.
   * Not in JIT mode, which does not use the options, nor for `vite preview`,
   * which compiles nothing.
   */
  function readTsconfigOptions(config: CheckedConfig, tsconfig: string | undefined): void {
    if (pluginOptions.jit || previewOnly) return
    // Also without a tsconfig: a build that watches may have had one before.
    const all = (tsconfig !== undefined && readAngularCompilerOptions(tsconfig)) || {}
    const { compilationMode, angularVersion } = pluginOptions
    const fromTsconfig = tsconfigOutputOptions(all, angularVersion)
    compilerOptions = outputOptions(options, fromTsconfig)
    const boolean = (value: unknown) => (typeof value === 'boolean' ? value : undefined)
    templateCheckOptions = {
      strictTemplates: boolean(all.strictTemplates),
      fullTemplateTypeCheck: boolean(all.fullTemplateTypeCheck),
    }
    if (tsconfig === undefined) return
    const name = relative(rolldownBuild?.cwd ?? '.', tsconfig) || tsconfig
    // Tests hand the hook a partial config.
    const logger = config.logger ?? console

    const { forbidOrphanComponents } = compilerOptions
    const errors = angularOptionErrors(
      { ...all, compilationMode, forbidOrphanComponents },
      angularVersion,
    )
    if (errors.length > 0) {
      const message = errors
        .map((error) => `${name}: error ${error.code ? `${error.code}: ` : ''}${error.message}`)
        .join('\n\n')
      if (config.command !== 'serve') throw new Error(message)
      logger.error(`[@oxc-angular/vite] ${message}`)
    }

    const deepReexports = deepReexportsWarning(all)
    if (deepReexports && compilationMode === 'partial' && config.command !== 'serve') {
      logger.warn(
        `[@oxc-angular/vite] ${name} sets angularCompilerOptions.generateDeepReexports to true. ` +
          deepReexports,
      )
    }

    for (const [option, value] of Object.entries(fromTsconfig)) {
      const used = compilerOptions[option as keyof typeof compilerOptions]
      if (value === used) continue
      logger.warn(
        `[@oxc-angular/vite] ${name} sets angularCompilerOptions.${option} ` +
          `to ${value}, but the plugin's ${option} option is ${used}, which this build uses. ` +
          `Remove the option from angular() to use the value of the tsconfig ` +
          `(or change the tsconfig).`,
      )
    }
    // Not used, since the tests and the dev server of a library compile it in full mode.
    if (
      all.compilationMode === 'partial' &&
      compilationMode !== 'partial' &&
      config.command !== 'serve'
    ) {
      logger.warn(
        `[@oxc-angular/vite] ${name} sets angularCompilerOptions.compilationMode ` +
          `to partial, but the plugin's compilationMode option is ${compilationMode}` +
          `${options.compilationMode === undefined ? ' (its default)' : ''}. ` +
          `The plugin does not apply the tsconfig's value: this build uses ${compilationMode}. ` +
          `To align them, pass \`compilationMode: 'partial'\` to angular() ` +
          `(or change the tsconfig).`,
      )
    }
  }

  /** `readTsconfigState` of the app's tsconfig, or of the `tsconfig.json` it may get. */
  function appTsconfigState(): TsconfigState & { has(file: string): boolean } {
    const root = resolvedConfig?.root ?? workspaceRoot
    const state = readTsconfigState(appTsconfigPath(resolvedConfig) ?? join(root, 'tsconfig.json'))
    // The watcher tells of the name on the disk, and an `extends` can have it in another case.
    const files = new Set(state.files.map(pathKey))
    return { ...state, has: (file) => files.has(pathKey(file)) }
  }

  /**
   * Restarts the dev server when an option that the output depends on changed in
   * the app's tsconfig, a config it extends or one it references, as `ng serve`
   * builds again. Compiling again is not enough: Vite's resolver keeps the
   * `paths` it has read, and its TypeScript transform keeps the options of all
   * but a `tsconfig.json`, so a page would mix old and new code.
   *
   * Not in Vitest, which owns the server and watches its config itself.
   */
  function restartOnTsconfigChange(server: ViteDevServer): void {
    const { config, watcher, environments } = server
    if (!environments || hasVitestPlugin(config.plugins)) return

    const read = () => {
      const state = appTsconfigState()
      for (const name of state.files) {
        const file = fileNames.onDisk(name)
        // Vite watches the root.
        if (!normalizePath(file).startsWith(`${config.root}/`) && existsSync(file)) {
          watcher.add(file)
        }
      }
      return state
    }
    let state = read()

    // Vite reloads the page for every change of a `tsconfig.json`. The page
    // loads again after a restart, and before it would still get old modules.
    let isRestarting = false
    for (const { hot } of Object.values(environments)) {
      const send = hot.send.bind(hot) as (...args: unknown[]) => void
      hot.send = (...args: unknown[]) => {
        const [payload] = args as [{ type?: string }]
        if (!isRestarting || payload.type !== 'full-reload') send(...args)
      }
    }

    const onChange = (file: string) => {
      if (!state.has(file)) return
      const last = state
      const next = read()
      if (!next.isValid) return
      state = next
      if (
        next.resolution === last.resolution &&
        next.transform === last.transform &&
        next.angular === last.angular
      ) {
        return
      }
      config.logger.info(
        `${normalizePath(relative(config.root, file))} changed, restarting server...`,
        { clear: true, timestamp: true },
      )
      isRestarting = true
      server.restart().then(
        () => {
          // This server goes on if the new one did not start (Vite logs why).
          isRestarting = false
          if (server.environments !== environments) return
          for (const { hot } of Object.values(environments)) {
            hot.send({ type: 'full-reload', path: '*' })
          }
        },
        (error: unknown) => {
          isRestarting = false
          config.logger.error(String(error), { timestamp: true })
        },
      )
    }
    // Before Vite's own listeners, which reload the page.
    watcher.prependListener('change', onChange)
    watcher.prependListener('add', onChange)
  }

  // The tsconfig of `vite build --watch`. Nothing can restart that build from
  // here, but the resolvers of Vite and Rolldown forget what they know, the
  // `paths` included, when a watched file is created or deleted. `stamp` is such
  // a file: a change of it makes one more build.
  let watchedTsconfig:
    | {
        state: ReturnType<typeof appTsconfigState>
        stamp?: string
        /** The environments that are watched, each by a watcher of its own. */
        environments: Set<unknown>
      }
    | undefined
  // Whether the next build has to read the `angularCompilerOptions` again.
  let hasNewAngularOptions = false

  /** Called when a build starts. */
  function watchTsconfig(
    context:
      | (Pick<Rolldown.PluginContext, 'addWatchFile' | 'meta' | 'warn'> & { environment?: unknown })
      | undefined,
  ): void {
    if (!context?.meta?.watchMode) return
    const watch = ({ files }: TsconfigState) => {
      for (const file of files) if (existsSync(file)) context.addWatchFile(fileNames.onDisk(file))
    }
    // Each build of Rolldown reads it again, but Rolldown does not watch the ones that it extends.
    if (rolldownBuild) return watch(appTsconfigState())
    if (resolvedConfig?.command !== 'build') return
    if (!watchedTsconfig) {
      watchedTsconfig = { state: appTsconfigState(), environments: new Set() }
      try {
        watchedTsconfig.stamp = createStampFile()
      } catch (error) {
        context.warn(
          'could not make a temporary file, so after a change of `paths` in the tsconfig ' +
            `the build has to be started again: ${String(error)}`,
        )
      }
    }
    const { state, stamp, environments } = watchedTsconfig
    environments.add(context.environment)
    watch(state)
    if (stamp !== undefined) context.addWatchFile(stamp)
    if (hasNewAngularOptions) {
      readTsconfigOptions(resolvedConfig, appTsconfigPath(resolvedConfig))
      hasNewAngularOptions = false
    }
  }

  function onWatchedTsconfigChange(file: string, warn: (message: string) => void): void {
    if (!watchedTsconfig?.state.has(file)) return
    const last = watchedTsconfig.state
    const next = appTsconfigState()
    if (!next.isValid) return
    watchedTsconfig.state = next
    if (next.angular !== last.angular) hasNewAngularOptions = true
    if (next.transform !== last.transform) {
      warn(
        `${relative(process.cwd(), file)} changed an option of the TypeScript transform. ` +
          'Vite keeps the old value until you start the build again.',
      )
    }
    const { stamp } = watchedTsconfig
    if (next.resolution === last.resolution || stamp === undefined) return
    try {
      if (existsSync(stamp)) rmSync(stamp)
      else writeFileSync(stamp, '')
    } catch (error) {
      warn(`could not change ${stamp}, so imports keep the old \`paths\`: ${String(error)}`)
    }
  }

  // How often the pages were told to load again.
  let pageReloads = 0

  function reloadPage(server: ViteDevServer, path = '*'): void {
    pageReloads++
    failedFiles.clear()
    server.ws.send({ type: 'full-reload', path })
  }

  // The tsconfig options that tell where ngtsc looks for a use of a class of
  // `deferredImports` outside of `@defer`. They change no output.
  let templateCheckOptions: Pick<TransformOptions, 'strictTemplates' | 'fullTemplateTypeCheck'> = {}

  // Helper: dispatch an HMR update for a specific component (identified
  // by its componentFile + className). Used by both external resource
  // and inline template/style branches. Returns true if dispatched.
  function dispatchComponentUpdate(
    server: ViteDevServer,
    componentFile: string,
    className: string,
  ): boolean {
    const classNames = componentsByFile.get(componentFile)
    if (!classNames || !classNames.has(className)) return false

    const componentId = `${componentFile}@${className}`
    // The HMR HTTP endpoint reads this map to decide whether to serve
    // the update module or an empty response.
    const timestamp = Math.max(Date.now(), lastTimestamp + 1)
    lastTimestamp = timestamp
    pendingHmrUpdates.set(componentId, timestamp)
    delete liveComponents.get(componentId)?.loaded
    dropUpdateError(componentId)

    // Invalidate the component's module so the next request reads fresh
    // template/style content. Module is per-file; safe to invalidate
    // once even if multiple components share it (subsequent dispatch
    // calls for siblings will no-op the invalidation).
    invalidateModules([componentFile], server)

    const encodedId = encodeURIComponent(hmrIds.get(componentId) ?? componentId)
    debugHmr('sending angular:component-update id=%s', encodedId)
    server.ws.send({
      type: 'custom',
      event: 'angular:component-update',
      data: { id: encodedId, timestamp },
    })
    return true
  }

  // Dispatch an HMR event for those of the components `classNames` of a file
  // that `isChanged` says the pages have an older version of. And for those
  // that wait for an update, or whose last one failed: the pages have not what
  // was saved before.
  function dispatchChangedComponents(
    server: ViteDevServer,
    componentFile: string,
    classNames: Iterable<string>,
    isChanged: (live: LiveComponent | undefined, className: string) => boolean,
  ): void {
    for (const className of classNames) {
      const componentId = `${componentFile}@${className}`
      if (
        pendingHmrUpdates.has(componentId) ||
        updateErrors.has(componentId) ||
        isChanged(liveComponents.get(componentId), className)
      ) {
        dispatchComponentUpdate(server, componentFile, className)
      } else {
        debugHmr('nothing changed for %s', componentId)
      }
    }
  }

  // The components of `file` that have the template or stylesheet `resource`. All
  // of them for what its inline styles are built from.
  function componentsUsing(file: string, resource: string): string[] {
    const classNames = [...(componentsByFile.get(file) ?? [])]
    const using = classNames.filter((className) => {
      const urls = hmrResourceUrls.get(`${file}@${className}`)
      return !urls || [...templatePaths(file, urls), ...stylePaths(file, urls)].includes(resource)
    })
    return using.length > 0 ? using : classNames
  }

  /**
   * Update the components that `file` is a template or stylesheet of, or that
   * have a stylesheet that is built from it. Returns whether there are any.
   */
  async function updateResourceOwners(file: string, server: ViteDevServer): Promise<boolean> {
    const compilation = fileChanges.start()
    try {
      return await updateOwnersOf(file, server)
    } finally {
      // A stylesheet can import others than before.
      const styles = [normalizePath(file), ...(styleDepOwners.get(normalizePath(file)) ?? [])]
      const files = () => styles.flatMap((style) => styleDepsCache.get(style) ?? [])
      fileChanges.end(compilation, [...readersOf(file)], files, false, server)
    }
  }

  async function updateOwnersOf(file: string, server: ViteDevServer): Promise<boolean> {
    const normalizedFile = normalizePath(file)
    // It may be empty for a moment. Sass reads what a stylesheet imports itself,
    // so wait for that before anything is compiled with it.
    const content =
      readersOf(file).size > 0 ? await readSource(file).catch(() => undefined) : undefined
    // An update that is told after this has the file, too.
    const readAt = lastTimestamp
    let handled = false
    let reloaded = false
    // The components to update. An event is not idempotent, and a component
    // can be reached several times over: by two of its styles sharing a
    // partial, by a partial that is also one of its direct styleUrls, or by a
    // file it uses in both decorator roles. Every repeat is redundant — the
    // update is keyed by `file@class` alone, and the HMR endpoint rereads the
    // component's resources from disk, so one event carries every change to
    // any of them (issue #453).
    const updates = new Map<string, Map<string, boolean>>()
    // Update the components in one owner file that have `resource`, unless it
    // has the `text` that they have. No text: it is not known.
    const dispatchOwner = (owner: string, resource: string, text: string | undefined): boolean =>
      dispatchChanged(
        owner,
        resource,
        (live) => text === undefined || live?.resources.get(resource) !== text,
      )
    const dispatchChanged = (
      owner: string,
      resource: string,
      isChanged: (live: LiveComponent | undefined) => boolean,
    ): boolean => {
      // Nor has the page a module that was only compiled for a server. What
      // that rendered may be in the page.
      const reason = failedFiles.has(owner)
        ? 'failed'
        : !componentsByFile.has(owner)
          ? 'is not loaded'
          : filesWithoutHmr.has(owner) && 'has a component without HMR code'
      if (reason) {
        debugHmr('%s %s, triggering full reload', owner, reason)
        if (!reloaded) reloadPage(server)
        reloaded = true
        handled = true
        return true
      }
      if (componentsByFile.get(owner)!.size === 0) return false
      let changes = updates.get(owner)
      if (!changes) updates.set(owner, (changes = new Map()))
      for (const className of componentsUsing(owner, resource)) {
        const live = liveComponents.get(`${owner}@${className}`)
        changes.set(className, changes.get(className) === true || isChanged(live))
      }
      handled = true
      return true
    }
    // Shared preprocessor dependency (e.g. a Sass partial): rebuild every
    // style compiled from it and HMR each owning component.
    if (styleDepOwners.has(normalizedFile)) {
      // Snapshot the owners: refreshStyleDeps mutates the owner sets via
      // registerStyleDeps, and a re-added style would otherwise be
      // visited again during live Set iteration.
      const styles = Array.from(styleDepOwners.get(normalizedFile)!)
      const refreshed = await Promise.all(styles.map(refreshStyle))
      for (const [index, stylePath] of styles.entries()) {
        for (const owner of styleComponentOwners.get(stylePath) ?? []) {
          if (dispatchChanged(owner, stylePath, refreshed[index]!)) {
            debugHmr('style dep HMR: %s -> %s -> %s', normalizedFile, stylePath, owner)
          }
        }
      }
    }
    // A changed file can be BOTH a shared dep of one component's style
    // and another component's direct templateUrl/styleUrl — process both
    // roles before returning (no early return above). The two decorator roles
    // are independent, not alternatives: one file can be a styleUrl of one
    // component and a templateUrl of another, so both owner sets are
    // dispatched (issue #450).
    if (styleComponentOwners.has(normalizedFile)) {
      const css = await styleRefreshes.run(normalizedFile, () => refreshStyleDeps(file))
      for (const owner of styleComponentOwners.get(normalizedFile) ?? []) {
        if (dispatchOwner(owner, normalizedFile, css)) {
          debugHmr('external resource HMR: %s -> %s', normalizedFile, owner)
        }
      }
    }
    const templateOwners = templateComponentOwners.get(normalizedFile)
    if (templateOwners) {
      let text = content
      if (text !== undefined && options.templateTransform) {
        try {
          text = options.templateTransform(text, resolve(file))
        } catch {
          // The update of the components reports it.
          text = undefined
        }
      }
      for (const owner of templateOwners) {
        if (dispatchOwner(owner, normalizedFile, text)) {
          debugHmr('external resource HMR: %s -> %s', normalizedFile, owner)
        }
      }
    }
    for (const [owner, changes] of updates) {
      const classNames = [...componentsByFile.get(owner)!].filter(
        (name) => changes.has(name) && updateOf(`${owner}@${name}`) <= readAt,
      )
      dispatchChangedComponents(server, owner, classNames, (_, name) => changes.get(name)!)
    }
    return handled
  }

  /** Updates the components again that `failedUpdates` are of, if their update still has failed. */
  function retryUpdates(failedUpdates: Iterable<string>, server: ViteDevServer): void {
    for (const id of failedUpdates) {
      if (!updateErrors.has(id)) continue
      const at = id.lastIndexOf('@')
      dispatchComponentUpdate(server, id.slice(0, at), id.slice(at + 1))
    }
  }

  /**
   * Tells the pages and the servers of file events that `modules` have missed, which were being
   * compiled then: it was not known yet that they are compiled from the file, or that they fail
   * without it. Vite, and what it made of the file itself, is as it should be after the event.
   */
  async function updateMissed({ files, modules }: MissedEvents, server: ViteDevServer) {
    debugHmr('%o missed the change of %o, or a new file', modules, files)
    // As in `watchChange`, where it was not known yet that something would fail.
    if (mayMissFile) forgetMissingFiles()
    invalidateModules(modules, server)
    const all = [...files, ...modules]
    const servers = serversWith(all, server)
    renewComponents(servers)
    for (const ssr of servers) reloadServer(ssr, all)
    if (!pluginOptions.liveReload) return

    const isReloaded = (id: string) => failedFiles.has(id) || jitResourceFiles.has(id)
    if ([...modules].some(isReloaded)) return reloadPage(server)
    const reloads = pageReloads
    for (const file of files) {
      const read = () => readSource(file)
      await updatePage({ file, timestamp: Date.now(), modules: [], read, server })
      // That gives the page all of them.
      if (reloads !== pageReloads) return
    }
    const hasMissed = (id: string) => modules.has(id.slice(0, id.lastIndexOf('@')))
    retryUpdates([...updateErrors.keys()].filter(hasMissed), server)
  }

  /**
   * Tell the pages that are open about an edit: an update of the components,
   * or a reload. Returns the modules that Vite is to update.
   */
  async function updatePage(ctx: HmrContext): Promise<ModuleNode[]> {
    debugHmr('handleHotUpdate file=%s', ctx.file)

    const normalizedFile = normalizePath(ctx.file)

    // ------------------------------------------------------------
    // Branch 1: external component resource (templateUrl / styleUrl)
    // ------------------------------------------------------------
    // Files like `foo.component.html` or `foo.component.scss` referenced
    // by a component get HMR — Angular's runtime hot-swaps templates and
    // styles without re-instantiating the component. Non-component
    // resources (e.g. global stylesheets in main.ts) fall through to
    // Vite's default CSS HMR pipeline so PostCSS/Tailwind etc. still
    // process them.
    // Every Vite-supported stylesheet language (CSS, Sass/SCSS, Less,
    // Stylus, PostCSS, SugarSS) plus HTML templates: preprocessCSS reports
    // deps for all of them, and their partials must reach this branch.
    // A template or style can have any other name (`templateUrl:
    // './icon.svg'`), and a style can be built from a script
    // (`tailwind.config.js`). A `.ts` one is left to the branches below:
    // it may be a component that Tailwind scans for class names.
    const isTsFile = ANGULAR_TS_REGEX.test(ctx.file)
    // For a `.ts` one, the page is reloaded below.
    if (!isTsFile && mayFixJitResource(ctx.file, false, ctx.server)) {
      debugHmr('file with an error: triggering full reload for %s', ctx.file)
      reloadPage(ctx.server)
      return ctx.modules
    }
    if (
      /\.(html?|css|scss|sass|less|styl|stylus|pcss|postcss|sss)$/.test(ctx.file) ||
      directTemplateUrls.has(normalizedFile) ||
      directStyleUrls.has(normalizedFile) ||
      (!isTsFile && styleDepOwners.has(normalizedFile))
    ) {
      const handled = await updateResourceOwners(ctx.file, ctx.server)
      // Angular HMR (component updates) has been dispatched for any
      // tracked resources. Modules still in Vite's graph — e.g. a global
      // stylesheet that imports the same partial — must keep flowing
      // through Vite's default pipeline; returning [] would drop them and
      // leave that CSS stale.
      //
      // A template we just hot-swapped is the one exception. Vite sends a
      // `full-reload` for any changed `.html` whose module list is empty
      // or holds no `js` module. Its client normally drops that payload
      // because the path does not match `location.pathname` — but in
      // `middlewareMode` the path is `*`, which always reloads. So the
      // update is applied and the page reloads on top of it (issue #443).
      //
      // `addWatchFile` in `transform` already put the template in the
      // graph as a `js` module, which clears that branch. Marking it
      // self-accepting makes it its own HMR boundary, so the update stops
      // there instead of propagating up and re-executing the component
      // `.ts` — a second evaluation would define a duplicate class
      // (NG0912) and leave `angular:component-update` patching a class
      // that is no longer mounted.
      //
      // The browser never imported the template, so Vite's client finds
      // no `hotModulesMap` entry and the update is a no-op there. The DOM
      // change comes entirely from `angular:component-update` above.
      //
      // Only the template's own node is marked. A variant the browser did
      // import — `./tpl.html?raw` and friends — keeps propagating to its
      // importers, which would otherwise hold a stale value: Vite would
      // stop at a module with no `import.meta.hot.accept` handler.
      //
      // The same for a template that the code names in another case: Vite is
      // told of it by both names.
      const isTemplate = handled || fileNames.othersOf(normalizedFile).length > 0
      if (isTemplate && TEMPLATE_REGEX.test(normalizedFile)) {
        if (!ctx.modules.some((mod) => isModuleForFile(mod, normalizedFile))) {
          const mod = await addTemplateModule(ctx.server.moduleGraph, normalizedFile)
          if (mod) ctx.modules.push(mod)
        }
        for (const mod of ctx.modules) {
          if (isModuleForFile(mod, normalizedFile)) markModuleSelfAccepting(mod)
        }
      }
      return updateOrReload(ctx)
    }

    // ------------------------------------------------------------
    // Branch 2: component .ts (has @Component decorator)
    // ------------------------------------------------------------
    // The transform pass populates componentsByFile for every component .ts.
    // A change here is either:
    //   (a) only the `template`, `templateUrl`, `styles` and `styleUrl(s)`
    //       fields changed, or were added or removed
    //       → HMR (no reload), matching Angular CLI's behavior.
    //   (b) anything else (class body, imports, other decorator metadata)
    //       → full reload, since Angular's runtime can't safely hot-swap
    //       class definitions.
    if (isTsFile && componentsByFile.has(ctx.file)) {
      const fileClassNames = componentsByFile.get(ctx.file)!

      // Fingerprint check: if the source with the templates and styles of
      // EVERY compiled component left out hashes the same as the cached
      // fingerprint, the diff is contained entirely in those (for one or more
      // components in the file) and we can HMR. The fingerprint of each
      // component then tells which of them changed, against what the pages
      // have: none, when the file is saved as it was.
      //
      // Not when the page shows an error: it has no component to update.
      const cachedFingerprint = componentFingerprintCache.get(ctx.file)
      const isFailed = [ctx.file, ...readersOf(ctx.file)].some((file) => failedFiles.has(file))
      if (cachedFingerprint !== undefined && !isFailed) {
        const newContent = await readSource(ctx.file).catch(() => '')
        const { fingerprint, components, componentFingerprints } = componentHmrFingerprint(
          newContent,
          ctx.file,
          [...fileClassNames],
        )
        if (fingerprint === cachedFingerprint) {
          debugHmr('template/styles-only change, dispatching HMR for %s', ctx.file)
          dispatchChangedComponents(
            ctx.server,
            ctx.file,
            fileClassNames,
            (live, className) =>
              live?.fingerprint === undefined ||
              live.fingerprint !== componentFingerprints[components.indexOf(className)],
          )
          // Vite updates what else is made of the file: a stylesheet that Tailwind builds from
          // the class names in it, or a module that imports its text (`./a.ts?raw`).
          return updateOrReload(
            ctx,
            ctx.modules.filter((mod) => !isModuleForFile(mod, normalizedFile)),
          )
        }
      }

      // Anything else in a component .ts is a full reload. Also when an
      // update is pending (the template was saved just before the class):
      // it has the new template only, for a class that lacks what the
      // template now binds to. The reload brings both.
      dropUpdatesOf([ctx.file, ...readersOf(normalizedFile)])
      // Of what the page no longer has. The next edit may undo this one before
      // the file compiled again, or after it failed to.
      componentFingerprintCache.delete(ctx.file)
      debugHmr('component .ts: triggering full reload for %s', ctx.file)
      const componentModule = ctx.server.moduleGraph.getModuleById(ctx.file)
      if (componentModule) ctx.server.moduleGraph.invalidateModule(componentModule)
      resourceCache.delete(normalizedFile)
      reloadPage(ctx.server, ctx.file)
      return []
    }

    // ------------------------------------------------------------
    // Branch 3: plain (non-component) .ts
    // ------------------------------------------------------------
    // Utility modules, services, constants, route configs, type-only
    // files. Angular's runtime HMR only refreshes template/style
    // metadata on already-mounted instances; constants and bindings
    // captured by component constructors are not re-pulled. Vite's
    // default propagation accepts via the importing component's HMR
    // boundary without re-rendering — leaving the DOM stale. Match
    // Angular CLI's official behavior and full-reload.
    //
    // Use `normalizedFile` for the node_modules check — on Windows
    // `ctx.file` may contain backslashes; `normalizePath` converts to
    // forward slashes so the substring match works cross-platform.
    //
    // The same goes for another file that the compiler read a value from
    // (`./config.js`): its import may be gone from the output, so that Vite
    // knows no importer.
    if (
      (isTsFile && !normalizedFile.includes('/node_modules/')) ||
      scriptDepReaders.has(normalizedFile)
    ) {
      debugHmr('plain script: triggering full reload for %s', ctx.file)
      dropUpdatesOf(readersOf(normalizedFile))
      for (const mod of ctx.modules) {
        ctx.server.moduleGraph.invalidateModule(mod)
      }
      reloadPage(ctx.server, ctx.file)
      return []
    }

    // ------------------------------------------------------------
    // Branch 4: anything else
    // ------------------------------------------------------------
    // Non-Angular files (json, images, etc.).
    return updateOrReload(ctx)
  }

  /**
   * Whether Vite would end an update of `mod` at a component that imports it. The
   * module of a component accepts each update and does nothing (the compiler writes
   * `import.meta.hot.accept(() => {})`), so the page keeps the component with what
   * it imported before.
   */
  function endsAtComponent(mod: GraphNode, seen = new Set<GraphNode>()): boolean {
    if (mod.isSelfAccepting || seen.has(mod)) return false
    seen.add(mod)
    // Other tools call the hook with objects that have no more than an id.
    return [...(mod.importers ?? [])].some(
      (importer) =>
        !importer.acceptedHmrDeps.has(mod) &&
        (importer.isSelfAccepting
          ? componentsByFile.has(importer.id ?? '')
          : endsAtComponent(importer, seen)),
    )
  }

  /**
   * Leaves the `modules` of the edited file to Vite, unless a component has one by
   * an import (`./data.json`, `./part.html?raw`, the build of a library). The page
   * is reloaded then, as for a `.ts` file and as in the Angular CLI.
   */
  function updateOrReload({ file, server, modules: all }: HmrContext, modules = all): ModuleNode[] {
    if (!modules.some((mod) => endsAtComponent(mod))) return modules
    debugHmr('imported by a component: triggering full reload for %s', file)
    for (const mod of modules) server.moduleGraph.invalidateModule(mod)
    reloadPage(server)
    return []
  }

  /**
   * What the compiler has to do in a file with the text `code`: nothing, unless `isCompiled`. It
   * compiles a file with what it finds in others.
   */
  function reasonsToCompile(code: string) {
    // Quick check for Angular decorators - avoids parsing files without them
    // OXC handles @Component, @Directive, @NgModule, @Injectable, @Pipe, @Service.
    // The compiler also takes one imported from `@angular/core` under another
    // name (`@Cmp(...)`, `@ng.Component(...)`); such a file still names
    // `@angular/core` and the decorator.
    const namesCore = code.includes('@angular/core')
    const hasAngularDecorator =
      code.includes('@Component') ||
      code.includes('@Directive') ||
      code.includes('@NgModule') ||
      code.includes('@Injectable') ||
      code.includes('@Pipe') ||
      code.includes('@Service') ||
      (namesCore && /\b(?:Component|Directive|NgModule|Injectable|Pipe|Service)\b/.test(code))
    // ngtsc names the signals of every file it emits (its implicit signal
    // debugName transform), so a file without a decorator is still
    // compiled when it calls a signal API from `@angular/core` (or
    // `httpResource` from `@angular/common`). The JIT build has no such
    // transform.
    const mayNameSignals =
      !hasAngularDecorator &&
      !pluginOptions.jit &&
      (namesCore || code.includes('@angular/common')) &&
      SIGNAL_API_NAME_REGEX.test(code)
    // It also reports a class that uses Angular features without a
    // decorator (NG2007).
    const mayMissDecorator =
      !hasAngularDecorator &&
      !pluginOptions.jit &&
      (LIFECYCLE_HOOK_REGEX.test(code) || (namesCore && MEMBER_DECORATOR_REGEX.test(code)))
    // It warns about a list of classes that the components of an app can't
    // read (`export const Shared = [forwardRef(() => [A, B])]`).
    const mayForwardClasses =
      !hasAngularDecorator &&
      !pluginOptions.jit &&
      pluginOptions.compilationMode !== 'partial' &&
      namesCore &&
      code.includes('forwardRef')
    // It leaves out the export of an interface or type of another file
    // that is not written with `type`. Vite transforms each file on its
    // own and keeps it: "MISSING_EXPORT", or an error in the browser. In
    // JIT, only for a file that nothing else above is done to.
    const mayExportTypes =
      !hasAngularDecorator &&
      EXPORT_NAME_REGEX.test(code) &&
      IMPORT_REGEX.test(code) &&
      (!pluginOptions.jit ||
        ![SIGNAL_API_NAME_REGEX, LIFECYCLE_HOOK_REGEX, MEMBER_DECORATOR_REGEX].some((regex) =>
          regex.test(code),
        ))
    // With `useDefineForClassFields: false`, a derived class with fields
    // needs the constructor `tsc` writes, or an Angular class that
    // extends it here loses its dependencies.
    const mayInheritConstructor =
      !hasAngularDecorator &&
      !mayExportTypes &&
      !!pluginOptions.jit &&
      DERIVED_CLASS_REGEX.test(code)
    const isCompiled =
      hasAngularDecorator ||
      mayNameSignals ||
      mayMissDecorator ||
      mayForwardClasses ||
      mayExportTypes ||
      mayInheritConstructor
    return { hasAngularDecorator, mayInheritConstructor, isCompiled }
  }

  // What the output of a file that `reasonsToCompile` finds nothing in depends on, besides its text.
  let outputKey: string | undefined
  function outputKeyForVitest(): string {
    if (outputKey === undefined) {
      const { resolution, transform } = appTsconfigState()
      outputKey = JSON.stringify([
        readPackageJson(fileURLToPath(new URL('../package.json', import.meta.url)))?.version,
        pluginOptions.angularVersion,
        options,
        usesZoneJs(options.zoneless, resolvedConfig.root),
        resolution,
        transform,
      ])
    }
    return outputKey
  }

  /**
   * Whether to turn on Vite's `resolve.tsconfigPaths` for `options.tsconfig`: the dev server and
   * Vitest read no `paths` without it. A build does, through Rolldown's `tsconfig`, but only for what
   * Vite has not found, while `ng build` prefers them to an installed package.
   */
  function resolvesPaths(command: 'build' | 'serve', viteVersion = ''): boolean {
    // Vite 8.2 and older read the nearest `tsconfig.json`, which can have other `paths`.
    const [major, minor] = viteVersion.split('.').map(Number)
    const isOld = major < 8 || (major === 8 && minor < 3)
    if (command === 'build' && isOld) return false
    const { hasPaths, hasPathToTypes } = readTsconfigState(resolve(options.tsconfig!))
    // Vite would look for each import, for nothing.
    if (!hasPaths) return false
    // Vite would load a declaration file as the module. esbuild, and so the CLI, passes over it.
    return !hasPathToTypes
  }

  /**
   * Main Angular plugin for file transformation.
   */
  function angularPlugin(): Plugin & VitestPluginHooks {
    return {
      name: '@oxc-angular/vite',
      async config(config, { command, isPreview }) {
        watchMode = command === 'serve'
        previewOnly = isPreview === true
        inlineBuild = config.build
          ? {
              cssMinify: config.build.cssMinify,
              minify: config.build.minify,
            }
          : undefined

        // Like the Angular CLI, which always sets it: Sass then says nothing of
        // the deprecations in the stylesheets of packages.
        const sassOptions = config.css?.preprocessorOptions
        const quietDeps = Object.fromEntries(
          (['scss', 'sass'] as const)
            .filter((language) => sassOptions?.[language]?.quietDeps === undefined)
            .map((language) => [language, { quietDeps: true }]),
        )

        // An include wins over an exclude: keep the user's exclude.
        const clientDeps = [config.environments?.client?.optimizeDeps, config.optimizeDeps]
        const excluded = clientDeps.flatMap((deps) => deps?.exclude ?? [])
        const include = (name: string) => (excluded.includes(name) ? [] : [name])
        // Without discovery, Angular may not be prebundled at all.
        const prebundlesAngular =
          !clientDeps.find((deps) => deps?.noDiscovery !== undefined)?.noDiscovery ||
          clientDeps.some((deps) => deps?.include?.some((name) => name.startsWith('@angular/')))
        return {
          css: {
            preprocessorOptions: quietDeps,
            lightningcss: lightningCssOptions(config.css?.lightningcss),
          },
          optimizeDeps: {
            // In JIT, every app module imports the compiler (through
            // `jitCompilerPlugin`), which the dependency scan cannot see.
            // Found only on the first request, it would be prebundled in a
            // second optimizer run (with a page reload when
            // `optimizeDeps.holdUntilCrawlEnd` is false).
            include: [
              'rxjs/operators',
              'rxjs',
              ...(loadsJitCompiler ? include('@angular/compiler') : []),
              // `@angular/platform-browser` is prebundled with it. An app that does
              // not import it, too, would load it once more for a package that is
              // not prebundled, and the page would stay empty.
              ...(excluded.length > 0 && prebundlesAngular ? include('@angular/common') : []),
            ],
            exclude: ['@angular/platform-server'],
          },
          ...(options.tsconfig && {
            // Vite's own option (Vite 8.3+) is what its TypeScript transform
            // reads; without it, each file gets the nearest `tsconfig.json`,
            // and an app tsconfig such as `tsconfig.app.json` (or the base
            // config it extends) never sets `useDefineForClassFields` (#73).
            // Absolute: Vite resolves a relative path from its `root`, while
            // Rolldown and the compiler read it from the working directory.
            ...(config.tsconfig === undefined && { tsconfig: resolve(options.tsconfig) }),
            ...(config.resolve?.tsconfigPaths === undefined &&
              resolvesPaths(command, this.meta?.viteVersion) && {
                resolve: { tsconfigPaths: true },
              }),
            build: {
              rolldownOptions: {
                tsconfig: options.tsconfig,
              },
            },
          }),
        }
      },
      configResolved(config) {
        resolvedConfig = config
        rootNames = RootNames.of(config.root ?? workspaceRoot)
        nameTsconfigByRoot(config)
        isFirstBuild = true
        const cssPlugin = cssPluginOf(config)
        if (cssPlugin && !styleConfigs.has(cssPlugin)) styleConfigs.set(cssPlugin, config)
        if (config.command === 'serve' || config.build?.watch) {
          renewImports = renewStyleImports(config)
        }
        pluginOptions.angularVersion = angularVersionFor(config.root ?? workspaceRoot)
        checkAngularVersion(config, config.root ?? workspaceRoot)
        readTsconfigOptions(config, appTsconfigPath(config))
      },
      options(inputOptions) {
        if (!resolvedConfig) return startRolldownBuild(inputOptions, this.meta.watchMode)
      },
      // Files may have changed since the last build of this plugin object. In a
      // build that `vite build --watch` repeats, `watchChange` drops the ones
      // that did, and the others need not be read and preprocessed again.
      buildStart() {
        if (rolldownBuild) {
          rolldownStyles.startBuild()
          checkRolldownBuild(this)
        } else if (isOfOtherVite(this.environment)) {
          otherViteStyles ??= new Map()
          for (const styles of otherViteStyles.values()) styles.startBuild()
        }
        clearModuleCache()
        renewImports?.()
        if (isFirstBuild || !this.meta?.watchMode) {
          startStyleCycle()
          resourceCache.clear()
        }
        isFirstBuild = false
        watchTsconfig(this)
      },
      closeWatcher() {
        if (!watchedTsconfig) return
        const { environments } = watchedTsconfig
        environments.delete(this.environment)
        // The stamp is still watched here, so it stays until the process exits. On Windows, the
        // main thread can hang for ever when a watched directory changes while Rolldown's watcher
        // stops (https://github.com/notify-rs/notify/issues/1051, not fixed in Rolldown 1.6).
        if (environments.size === 0) watchedTsconfig = undefined
      },
      async buildEnd() {
        const all = [rolldownStyles, ...(otherViteStyles?.values() ?? [])]
        await Promise.all(all.map((styles) => styles.endBuild()))
      },
      outputOptions(options) {
        outputMinify = options.minify
        return null
      },
      // Safety net: resolve @ng/component virtual modules in SSR context.
      // The browser serves these via HTTP middleware, but Vite's module runner
      // (used by Nitro/SSR) resolves through plugin hooks instead.
      resolveId: {
        // The bundler tests the filter itself: it does not call into JavaScript
        // for each import of the build.
        filter: { id: COMPONENT_MODULE_REGEX },
        handler(source, _importer, options) {
          if (options?.ssr && source.includes(ANGULAR_COMPONENT_PREFIX)) {
            // Return as virtual module (with \0 prefix per Vite convention)
            return `\0${source}`
          }
        },
      },
      load: {
        filter: { id: COMPONENT_MODULE_REGEX },
        handler(id, options) {
          if (options?.ssr && id.startsWith('\0') && id.includes(ANGULAR_COMPONENT_PREFIX)) {
            // Return empty module — SSR doesn't need HMR update modules
            return 'export default undefined;'
          }
        },
      },
      configureServer(server) {
        viteServer = server
        watchedFiles.clear()
        fileNames.follow(server.watcher, server.config.root)
        restartOnTsconfigChange(server)
        fileChanges.watch(server)

        // No custom file watcher — Vite's chokidar already watches every file
        // it knows about, and `transform()` has it watch component templates and
        // styles. All FS-event dispatch happens in `handleHotUpdate` below.
        //
        // Earlier versions of this plugin used `node:fs.watch(file, …)` per
        // resource and called `server.watcher.unwatch(file)` to suppress
        // Vite's default behavior. That setup misses single-`writeFile` events
        // on macOS (the AI-tool/IDE pattern that hits FSEvents coalescing
        // bugs) and silently drops 'rename' events from atomic-rename saves
        // (vim, IntelliJ). The `handleHotUpdate` hook is the canonical Vite
        // plugin extension point for what we need; using it lets Vite's
        // single watcher do its job, simplifying the plugin and matching how
        // Angular CLI's `@angular/build` esbuild dev server is structured.

        // Listen for angular:invalidate events from client
        // When Angular's runtime HMR update fails, it sends this event to trigger a full reload
        server.ws.on(
          'angular:invalidate',
          (data: { id: string; message: string; error: boolean }) => {
            console.warn(`[Angular HMR] Runtime update failed for ${data.id}: ${data.message}`)
            reloadPage(server)
          },
        )

        // HMR component update endpoint
        if (pluginOptions.liveReload) {
          const angularComponentMiddleware: Connect.HandleFunction = async (
            req: Connect.IncomingMessage,
            res: ServerResponse<Connect.IncomingMessage>,
            next: Connect.NextFunction,
          ) => {
            if (!req.url?.includes(ANGULAR_COMPONENT_PREFIX)) {
              next()
              return
            }
            const send = (hmrModule: string) => {
              res.setHeader('Content-Type', 'text/javascript')
              res.setHeader('Cache-Control', 'no-cache')
              res.end(hmrModule)
            }

            const requestUrl = new URL(req.url, 'http://localhost')
            // `get` already decodes the percent-encoded id the HMR
            // initializer put in `id`; a second decodeURIComponent would
            // corrupt ids containing a literal `%` (e.g. `a%2Fb.ts`, or a
            // bare `%` which throws URIError).
            const hmrId = requestUrl.searchParams.get('c')

            if (!hmrId) {
              res.statusCode = 400
              res.end()
              return
            }

            const componentId = componentOfHmrId.get(hmrId) ?? hmrId
            const atIndex = componentId.lastIndexOf('@')

            // Validate component ID format: should be "filePath@ClassName"
            if (atIndex === -1) {
              console.error(`[Angular HMR] Invalid component ID format: ${componentId}`)
              res.statusCode = 400
              res.end()
              return
            }

            const fileId = componentId.slice(0, atIndex)
            const className = componentId.slice(atIndex + 1)
            // `fileId` is the transform id verbatim, which is what the per-file
            // maps are keyed by. `resolvedId` is for the filesystem only: on
            // Windows it swaps Vite's forward slashes for backslashes.
            const resolvedId = resolve(process.cwd(), fileId)

            // Only return an HMR update module if `handleHotUpdate` queued
            // one for this component. On initial page load there are no
            // pending updates, so we return an empty response. This prevents
            // ɵɵreplaceMetadata from being called unnecessarily during
            // initial load, which would re-create views and cause errors
            // with @Required() decorators.
            const timestamp = pendingHmrUpdates.get(componentId)
            if (timestamp === undefined) {
              const served = servedHmrUpdates.get(componentId)
              if (!served) {
                send('')
                return
              }
              // Another page got it. A page that loads the component asks with
              // the current time: it needs the update, too, if it can have what
              // was compiled before that.
              const isTold = String(served.timestamp) === requestUrl.searchParams.get('t')
              const { compiledAfter = 0, outdatedBy } = liveComponents.get(componentId) ?? {}
              const isStale = compiledAfter < served.timestamp || outdatedBy === served.timestamp
              send(isTold || isStale ? served.hmrModule : '')
              return
            }

            // If the requested className isn't (or is no longer) in the
            // file, the pending slot is stale and would otherwise stick
            // around indefinitely because the transient-empty preservation
            // logic below assumes a future save will resolve it. Consume
            // and return empty.
            if (!componentsByFile.get(fileId)?.has(className)) {
              dropUpdate(componentId)
              send('')
              return
            }

            // What the page gets instead of this one. Another page that asked at
            // the same time may have got it: all get the same, since a file can
            // have been edited in between. And nothing if the page has the result
            // of an edit since then: this is from before that.
            const servedInstead = (): string | undefined => {
              const served = servedHmrUpdates.get(componentId)
              if (!served || served.timestamp < timestamp) return undefined
              return served.timestamp === timestamp ? served.hmrModule : ''
            }

            // Not one of an edit since then: this may be from before it.
            const consume = (hmrModule: string, live?: ComponentContent) => {
              if (pendingHmrUpdates.get(componentId) !== timestamp) return
              pendingHmrUpdates.delete(componentId)
              servedHmrUpdates.set(componentId, {
                timestamp,
                hmrModule,
                content: live,
                compiledAt: performance.now(),
              })
              if (!live) return
              const known = liveComponents.get(componentId)
              // All pages have it now, besides one that has loaded the component since it was sent.
              // That can be from what the files were before another edit.
              const { merged, isSame } = mergeContent(known?.loaded, live)
              liveComponents.set(componentId, {
                ...known,
                ...merged,
                ...(!isSame && { outdatedBy: timestamp }),
              })
            }

            // Show the errors in the page, which goes on with the component it
            // has, like the Angular CLI's. Consume the pending slot to prevent
            // repeated failed compilations on every subsequent browser request.
            const fail = (errors: ReportedError[]) => {
              mayMissFile = true
              const instead = servedInstead()
              if (instead !== undefined) {
                send(instead)
                return
              }
              consume('')
              failUpdate(server, componentId, errors)
              hasFailed = true
              send('')
            }

            const compilation = fileChanges.start()
            let hasFailed = false
            try {
              const source = await readSource(resolvedId).catch((error: NodeJS.ErrnoException) => {
                if (error.code === 'ENOENT') return undefined
                throw error
              })
              // Deleted, as when another branch is checked out. That is an event of its own. If the
              // file is only gone for a moment, the pending entry is for the event after that.
              if (source === undefined) {
                send('')
                return
              }
              const dir = dirname(resolvedId)

              // One Rust call parses the file and compiles the class the way
              // `transform` does: same options (so `preserveWhitespaces`, i18n
              // message names, the Angular version and the file path behind
              // error locations match), same metadata evaluation (imported
              // values included), same style finishing. A class the transform
              // did not compile gets no module.
              //
              // The compiler cannot read files, so it names the resources it
              // was not given: the class's `templateUrl` and `styleUrls`, then
              // the template's stylesheet `<link>`s, which are only known once
              // the template is parsed. They are read fresh from disk
              // (templates through `templateTransform`, stylesheets through
              // the cycle-shared `compileStyle`) and the class compiled again.
              // The URLs the last update needed are read up front, so a
              // repeat edit compiles once.
              //
              // A stylesheet that cannot be read stays missing, and like any
              // other error fails the update: the page keeps the component as
              // it is. The compiler will not turn a disk source that is not
              // the one `transform` compiled (another plugin's `load` /
              // `transform`) into a definitive `styles: []` that wipes live CSS
              // either: the fingerprints differ then.
              const resources: PlainResources = {
                templates: {},
                styles: {},
                processedStyles: resolvedConfig && [],
              }
              const styleContext = styleContextFor(source)
              const { errors } = styleContext
              const attempted = new Set<string>()
              const readTemplate = async (url: string) => {
                const templatePath = resourcePath(dir, url)
                let content = await readResource(templatePath)
                if (options.templateTransform) {
                  content = options.templateTransform(content, templatePath)
                }
                resources.templates[url] = content
              }
              const readStyle = async (url: string) => {
                const stylePath = resourcePath(dir, url)
                let content: string
                try {
                  content = await readResource(stylePath)
                } catch {
                  return
                }
                const compiled = await compileComponentStyle(stylePath, content, styleContext)
                if (compiled.css === undefined) errors.push(compiled.error)
                resources.styles[url] = [compiled.css ?? '']
              }
              const known = hmrResourceUrls.get(componentId)
              if (known) {
                for (const url of known.templateUrls) {
                  await readTemplate(url).catch(() => {})
                }
                for (const url of known.styleUrls) await readStyle(url)
              }

              const compiledClassNames = [...(componentsByFile.get(fileId) ?? [])]
              const transformOptions = transformOptionsFor(fileId, false)
              const compile = () =>
                withModuleCache(
                  (modules) =>
                    compileComponentHmrUpdate(
                      source,
                      fileId,
                      className,
                      transformOptions,
                      {
                        ...resources,
                        templates: Object.fromEntries(
                          Object.entries(resources.templates).map(([url, text]) => [
                            url,
                            text || EMPTY_TEMPLATE,
                          ]),
                        ),
                      } as unknown as ResolvedResources,
                      {
                        sourceFingerprint: componentFingerprintCache.get(fileId),
                        compiledClassNames,
                      },
                      modules,
                    ),
                  true,
                )
              // The class's inline styles, new ones or with a changed import.
              const addInlineStyles = ({ processed, deps }: InlineStyles) => {
                resources.processedStyles!.push(...processed)
                addInlineStyleDeps(fileId, deps)
              }
              // As in `transform`. Of several classes, the styles are not known
              // to be of this one.
              if (
                styleContext.config &&
                source.includes('styles') &&
                expectsChangedInlineStyles() &&
                compiledClassNames.length === 1
              ) {
                const { inlineStyles } = await withModuleCache((modules) =>
                  extractComponentUrls(source, fileId, transformOptions, modules, true),
                )
                const expected = await expectedInlineStyles(fileId, inlineStyles, styleContext)
                if (expected) addInlineStyles(expected)
              }
              const compileInlineStyles = async (styles: InlineStyle[]) => {
                if (styles.length === 0) return false
                const inline = await processInlineStyles(fileId, styles, styleContext)
                addInlineStyles(inline)
                return inline.changed
              }
              let result = await compile()
              for (;;) {
                const templateUrl = result.missingTemplateUrl
                const styleUrls = result.missingStyleUrls.filter(
                  (url) => !attempted.has(`s:${url}`),
                )
                const readsTemplate = templateUrl != null && !attempted.has(`t:${templateUrl}`)
                const stylesChanged = await compileInlineStyles(result.unprocessedStyles)
                if (!readsTemplate && styleUrls.length === 0 && !stylesChanged) break
                if (readsTemplate) {
                  attempted.add(`t:${templateUrl}`)
                  await readTemplate(templateUrl).catch(() => {})
                }
                for (const url of styleUrls) {
                  attempted.add(`s:${url}`)
                  await readStyle(url)
                }
                result = await compile()
              }

              // As `transform` reports them.
              if (result.missingTemplateUrl != null) {
                const message = `NG2008: Could not find template file '${result.missingTemplateUrl}'.`
                errors.push({ message })
              }
              for (const url of new Set(result.missingStyleUrls)) {
                errors.push({ message: `NG2008: Could not find stylesheet file '${url}'.` })
              }
              for (const error of result.errors) {
                if (error.severity === 'Error') errors.push(reportedDiagnostic(error, fileId))
              }
              // The edit can have changed them. Also when the update failed:
              // the file with the error, or one that is missing, is what the
              // next edit is of. Not when there was an edit since.
              const isLatest = pendingHmrUpdates.get(componentId) === timestamp
              const urls: ResourceUrls = {
                templateUrls: result.templateUrl != null ? [result.templateUrl] : [],
                styleUrls: [...result.styleUrls, ...result.templateStyleUrls],
              }
              if (isLatest && (errors.length > 0 || result.hmrModule)) {
                updateResourceUrls(fileId, className, urls, errors.length > 0)
              }
              // A failed compile must not be served as an (empty) update
              // module — that would call `ɵɵreplaceMetadata` with no
              // callback and throw inside the listener.
              if (errors.length > 0) {
                fail(errors)
                return
              }

              const instead = servedInstead()
              if (instead !== undefined) {
                send(instead)
                return
              }
              if (result.hmrModule) {
                consume(result.hmrModule, {
                  fingerprint: result.componentFingerprint ?? undefined,
                  resources: resourceTexts(fileId, urls, resources),
                  inlineStyles: resources.processedStyles ?? [],
                })
                clearUpdateError(server, componentId)
                send(result.hmrModule)
                return
              }
            } catch (e) {
              fail([{ message: (e as Error).message }])
              return
            } finally {
              fileChanges.end(compilation, [fileId], () => filesOf(fileId), hasFailed, server)
            }

            // The file does not have the class, for longer than `readSource` waits
            // for a file that is being saved. The next event of the file decides:
            // the pending entry is for an update that this one may not have.
            send('')
          }

          server.middlewares.use(angularComponentMiddleware)
        }
      },
      transform: {
        order: 'pre',
        filter: {
          id: { include: ANGULAR_TS_REGEX, exclude: [NODE_MODULES_REGEX, DTS_REGEX] },
        },
        handler: trackTransform(async function (code, id, options) {
          // Skip node_modules, and declarations: ngtsc compiles none either. A plugin that
          // bundles the declarations of a library (rolldown-plugin-dts, tsdown `dts`) makes
          // modules of them.
          if (NODE_MODULES_REGEX.test(id) || isDtsFile(id)) {
            return
          }
          const compiledAfter = lastTimestamp
          const startedAt = performance.now()

          if (pluginOptions.compilationMode === 'partial') transformedTsIds.add(id)

          const { hasAngularDecorator, mayInheritConstructor, isCompiled } = reasonsToCompile(code)
          // A class that just lost its decorator (in watch mode) keeps no Ivy metadata.
          if (!hasAngularDecorator) collectedDtsDeclarations.delete(id)
          // The page has no component of it now, also if the next edit brings the last one back.
          if (!hasAngularDecorator && !options?.ssr) componentFingerprintCache.delete(id)
          if (viteServer && options?.ssr) {
            if (hasAngularDecorator && /\bComponent\b/.test(code)) serverComponents.add(id)
            else serverComponents.delete(id)
          }
          // JIT: every app module imports the runtime compiler first (see
          // `jit`), compiled or not: `main.ts` or `app.config.ts` may import a
          // partial library before any component.
          const importsJitCompiler = loadsJitCompiler && !id.startsWith('\0')
          if (!isCompiled) {
            // Not compiled any more: it reads no other file through us.
            if (readerScriptDeps.has(id)) recordScriptDeps(id, [])
            if (importsJitCompiler)
              return prependJitCompilerImport(code, identitySourceMap(code, id))
            return
          }

          // Such a file has no component: nothing to resolve or register for HMR.
          if (!hasAngularDecorator) {
            if (tsdownCjsDtsPass) return
            const result = await transformFile(
              code,
              id,
              // The JIT transform only writes the constructors in a file
              // without a decorator.
              {
                ...transformOptionsFor(id, !!options?.ssr, this as any),
                jit: mayInheritConstructor,
              },
              emptyResources().resources,
            )
            // Same as for a component below: watch the files the compiler
            // read (an inlined `const enum` read leaves no import). In serve
            // mode they stay out of the module graph, unless `server.hmr` is
            // false; `handleHotUpdate` invalidates this file when one of them
            // changes.
            const fileDir = dirname(id)
            const readDeps = result.dependencies.map((dep) =>
              isAbsolute(dep) ? dep : resolve(fileDir, dep),
            )
            if (!watchMode) {
              addWatchFiles(this, readDeps)
            } else if (viteServer) {
              recordScriptDeps(id, readDeps.map(normalizeDep))
              for (const dep of readDeps) watchScript(dep, normalizeDep(dep))
              addScriptDepEdges(id, (file) => this.addWatchFile(file))
            }
            const error = combineErrors(
              result.errors.map((e) => reportedDiagnostic(e, id)),
              errorModule(id),
            )
            if (error) this.error(error)
            for (const warning of result.warnings) {
              this.warn(reportedWarning(warning, id, errorModule(id)))
            }
            const isChanged = result.code !== code
            if (importsJitCompiler) {
              const map = isChanged ? result.map : identitySourceMap(code, id)
              return prependJitCompilerImport(result.code, map)
            }
            return isChanged ? { code: result.code, map: result.map ?? null } : undefined
          }

          // Resolve external resources. JIT output never reads them: the Rust
          // JIT transform turns `templateUrl`/`styleUrl(s)` into
          // `angular:jit:*` imports that `jitPlugin` loads, and it registers
          // no components for HMR, so nothing downstream uses the reads or
          // the bookkeeping below.
          //
          // Outside JIT, `extractComponentUrls` is a second full parse of the
          // file. A file that never spells `templateUrl` or `styleUrl` almost
          // never has one, so it is compiled with no resources first; the
          // retry after the transform covers the rare file that does.
          const mayHaveResourceUrls =
            !pluginOptions.jit && (code.includes('templateUrl') || code.includes('styleUrl'))

          if (rolldownBuild && !tsdownCjsDtsPass && code.includes('Component')) {
            await rolldownStyles.load(workspaceRoot)
          }

          // Transform with Rust compiler. `extractComponentUrls` takes the same
          // options, so it evaluates the URLs exactly as the transform does.
          const transformOptions = transformOptionsFor(id, !!options?.ssr, this as any)
          // In JIT, the compiler lowers the others itself.
          if (
            (pluginOptions.jit || /\bjit\b/.test(code)) &&
            !nativeDecorators.isDisabled &&
            mayHaveDecorator(code, true)
          ) {
            const { experimentalDecorators } = await nativeDecorators.optionsOf(id)
            transformOptions.experimentalDecorators = experimentalDecorators
          }

          const styleContext = styleContextFor(code, this)

          const readsStyles =
            !!styleContext.config &&
            !pluginOptions.jit &&
            code.includes('styles') &&
            expectsChangedInlineStyles()

          let { resources, dependencies, inlineStyles } =
            mayHaveResourceUrls || readsStyles
              ? await resolveResources(code, id, transformOptions, styleContext, readsStyles)
              : emptyResources()

          const inlineStyleDeps = new Set<string>()
          const expected = await expectedInlineStyles(id, inlineStyles, styleContext)
          if (expected) {
            for (const dep of expected.deps) inlineStyleDeps.add(dep)
            plainResources(resources).processedStyles = expected.processed
            inlineStyleFiles++
            if (expected.changed) changedInlineStyleFiles++
          }

          let result = await transformFile(code, id, transformOptions, resources)

          // The compiler reads a key the way the parser does, so a component
          // can still name a resource without the plain text: an escaped key
          // (`style\u0055rls`) or a computed key folded from a same-file
          // constant. It then reports the URL as COMPONENT_RESOURCE_NOT_FOUND,
          // since resources were passed but held none. Such an error on the
          // fast path reruns the file through the full resolution, which
          // makes the fast path give exactly the old result: with no URL in
          // the file, `resolveResources` would have passed these same empty
          // resources. Other errors (a template syntax error, say) would come
          // back the same from the rerun, so they do not trigger it. Missing
          // template `<link>`s (one error each) are left to the step below:
          // the URL extraction cannot find them.
          if (
            !pluginOptions.jit &&
            !mayHaveResourceUrls &&
            result.errors.filter(isResourceNotFound).length > result.missingLinkUrls.length
          ) {
            ;({ resources, dependencies } = await resolveResources(
              code,
              id,
              transformOptions,
              styleContext,
              false,
            ))
            result = await transformFile(code, id, transformOptions, resources)
          }

          // A template's `<link rel="stylesheet" href="...">` is one more
          // stylesheet of the component: ngtsc loads it like a `styleUrl`,
          // relative to the component file, and compiles it into `styles`.
          // Only the transform parses the template, so it reports the hrefs
          // it was not given; they are read and preprocessed like `styleUrls`
          // (and are direct styles for HMR), and the file is compiled once
          // more. Hrefs that still cannot be read stay
          // COMPONENT_RESOURCE_NOT_FOUND.
          //
          // Inline styles are the same: the compiler lists the ones it finds,
          // and the file is compiled again if preprocessing changes one.
          let stylesChanged = false
          for (const linkUrl of new Set(result.missingLinkUrls)) {
            const { styles } = plainResources(resources)
            if (await resolveStyle(dirname(id), linkUrl, styles, dependencies, styleContext)) {
              stylesChanged = true
            }
          }
          if (result.unprocessedStyles.length > 0) {
            const inline = await processInlineStyles(id, result.unprocessedStyles, styleContext)
            for (const dep of inline.deps) inlineStyleDeps.add(dep)
            plainResources(resources).processedStyles!.push(...inline.processed)
            stylesChanged ||= inline.changed
            inlineStyleFiles++
            if (inline.changed) changedInlineStyleFiles++
          }
          if (stylesChanged) {
            result = await transformFile(code, id, transformOptions, resources)
          }
          if (styleContext.errors.length > 0) {
            // As in `registerFailedStyle`: the error may be fixed in a partial.
            const known = styleDepsCache.get(inlineStylesKey(id)) ?? []
            for (const dep of known) inlineStyleDeps.add(dep)
          }
          registerStyleDeps(inlineStylesKey(id), inlineStyleDeps)

          // Resource deps (templates/styles) plus files the compiler read to
          // resolve imported decorator-metadata values (`result.dependencies`).
          // Those `import` statements are often elided from the emitted JS —
          // the module graph would not cover `meta.ts`, so without this, edits
          // to metadata files leave stale compiled output. `result.dependencies`
          // also carries raw `templateUrl`/`styleUrl` strings — they can be
          // relative, so absolutize them against the component's directory.
          const componentDir = dirname(id)
          const { templates, styles } = plainResources(resources)
          // The URLs that look like the path of a file read. Not looked up in
          // the objects themselves: there can be thousands of paths.
          const rootedUrls = [...Object.keys(templates), ...Object.keys(styles)].filter(isAbsolute)
          const allDeps = dependencies.concat(
            result.dependencies.map((dep) =>
              isAbsolute(dep) && !rootedUrls.includes(dep) ? dep : resourcePath(componentDir, dep),
            ),
          )

          // Track dependencies for resource cache invalidation and HMR.
          // `handleHotUpdate` below dispatches based on `templateComponentOwners`
          // and `styleComponentOwners`. Preprocessor deps can resolve outside the root
          // (shared monorepo packages, configured include paths), so they are
          // registered with the watcher explicitly below.
          //
          // `addWatchFile` does more than watch: `vite:import-analysis` folds
          // plugin-added imports into the module graph, so each resource
          // becomes a real module with this component `.ts` as its importer.
          // That is load-bearing for templates. Vite full-reloads a changed
          // `.html` whose module list is empty or holds no `js` module, and a
          // template we hot-swap ourselves must not be in either state. See
          // `handleHotUpdate` and https://github.com/voidzero-dev/oxc-angular-compiler/issues/443.
          if (watchMode && viteServer) {
            // Script files the compiler read stay out of the graph (only
            // templates may join it, see below), unless `server.hmr` is
            // false; `handleHotUpdate` invalidates this file when one of
            // them changes.
            const normalizedDeps = allDeps.map(normalizeDep)
            recordScriptDeps(id, normalizedDeps)
            addScriptDepEdges(id, (file) => this.addWatchFile(file))

            // Prune stale reverse mappings: if this component previously
            // referenced different resources (e.g., templateUrl was renamed),
            // drop the old entries so `handleHotUpdate` stops treating them
            // as component-owned.
            const newDeps = new Set(normalizedDeps)
            const oldResources = componentResources.get(id)
            for (const resource of oldResources ?? []) {
              if (newDeps.has(resource)) continue
              oldResources!.delete(resource)
              removeOwner(styleComponentOwners, resource, id)
              removeOwner(templateComponentOwners, resource, id)
            }

            if (inlineStyleDeps.size) {
              ownInlineStyles(id, inlineStyleDeps)
              if (resolvedConfig?.server?.hmr === false) {
                for (const dep of inlineStyleDeps) this.addWatchFile(dep)
              }
            }

            for (const [index, dep] of allDeps.entries()) {
              const normalizedDep = normalizedDeps[index]
              const isStyle = directStyleUrls.has(normalizedDep)
              const isTemplate = directTemplateUrls.has(normalizedDep)
              // A script file the compiler read is no resource: it has no
              // update of its own (see `scriptDepReaders`).
              if (!isStyle && !isTemplate && SCRIPT_REGEX.test(normalizedDep)) {
                watchScript(dep, normalizedDep)
                continue
              }
              // Track reverse mapping for HMR: resource → component
              ownResource(normalizedDep, id)
              // Every component that uses a style directly is an owner of it.
              if (isStyle) addOwner(styleComponentOwners, normalizedDep, id)
              // Every component that uses an external template is an owner of
              // it. Membership is by ROLE (`directTemplateUrls`), not by
              // extension — a templateUrl may point at any file name.
              if (isTemplate) addOwner(templateComponentOwners, normalizedDep, id)
              // Watch the file so edits reach `handleHotUpdate` even when it
              // lives outside the dev-server root.
              watchFile(dep, normalizedDep)
              // Templates only, unless `server.hmr` is false (below).
              //
              // Styles must stay out of the graph: the import edge makes Vite
              // propagate a style change up to this component `.ts` and
              // re-execute it, which defines a duplicate class and leaves
              // `angular:component-update` patching a class that is no longer
              // mounted. Styles never needed it — Vite only force-reloads on
              // `.html`.
              //
              // With `liveReload: false`, too: `handleHotUpdate` then has a
              // module to stop the update at, and Vite does not reload.
              if (TEMPLATE_REGEX.test(normalizedDep)) {
                this.addWatchFile(dep)
              } else if (resolvedConfig?.server?.hmr === false && (isTemplate || isStyle)) {
                // With `server.hmr: false` (always under Vitest) nothing
                // propagates HMR, so templates (whatever `liveReload` is),
                // styles and their preprocessor deps can all take the edge.
                // Vitest finds the tests to re-run through it, and Vite drops
                // this component's cached transform.
                this.addWatchFile(dep)
                for (const styleDep of styleDepsCache.get(normalizedDep) ?? []) {
                  if (styleDep !== normalizedDep) this.addWatchFile(styleDep)
                }
              }
            }
          }

          // A build (`vite build --watch`) has no `handleHotUpdate`: the
          // bundler's watcher re-runs this transform only for files it was
          // told about. An import the compiler inlined and elided (a `const
          // enum` read), or one it read a decorator value from, is no module
          // edge, so without this an edit to that file leaves this output
          // stale. Serve mode is left as above: there, `addWatchFile` puts
          // the file in Vite's module graph, which only templates may join.
          //
          // A partial of a stylesheet is no dependency of the compiler. Its
          // owners' CSS is dropped by `watchChange`, once it is watched.
          if (!watchMode) {
            addWatchFiles(this, allDeps)
            // `dependencies` has every stylesheet, without the script files the
            // compiler read, which can be thousands.
            for (const dep of dependencies) {
              addWatchFiles(this, styleDepsCache.get(normalizePath(dep)) ?? [])
            }
            addWatchFiles(this, inlineStyleDeps)
          }

          // Report errors and warnings
          const error = combineErrors(
            [...styleContext.errors, ...result.errors.map((e) => reportedDiagnostic(e, id))],
            errorModule(id),
          )
          if (error) {
            watchForMissing(dependencies, this)
            this.error(error)
          }
          for (const warning of result.warnings) {
            this.warn(reportedWarning(warning, id, errorModule(id)))
          }

          // Library builds: stash the Ivy `.d.ts` member declarations for this
          // file so `dtsPlugin` can splice them into the emitted declarations.
          // In one step: another output of the bundle may be reading them.
          if (pluginOptions.compilationMode === 'partial' && result.dtsDeclarations.length > 0) {
            collectedDtsDeclarations.set(
              id,
              result.dtsDeclarations.map((decl) => ({
                className: decl.className,
                members: decl.members,
                namespaceImports: decl.namespaceImports,
              })),
            )
          } else {
            collectedDtsDeclarations.delete(id)
          }

          // Track component IDs for HMR — one entry per @Component class. Only of
          // what a page loads: the code for a server takes no updates, and
          // recording it as a file with no component would end those of the page.
          if (pluginOptions.liveReload && !options?.ssr) {
            // templateUpdates is keyed by HMR id (NAPI HashMap → JS object).
            const templateUpdateKeys = Object.keys(result.templateUpdates)
            debugTransform(
              'transform %s templateUpdates=%O deps=%O',
              id,
              templateUpdateKeys,
              dependencies,
            )
            const classNamesInFile = new Set<string>()
            for (const hmrId of templateUpdateKeys) {
              const atIdx = hmrId.lastIndexOf('@')
              if (atIdx === -1) continue
              const className = hmrId.slice(atIdx + 1)
              classNamesInFile.add(className)
              hmrIds.set(`${id}@${className}`, hmrId)
              dropUpdateError(`${id}@${className}`)
              componentOfHmrId.set(hmrId, `${id}@${className}`)
            }
            // Prune pending updates for components that USED to be in this
            // file but no longer are (e.g. a class was renamed or removed).
            // Without this, the HMR endpoint could find a stale
            // `pendingHmrUpdates` entry pointing at a className that's gone,
            // resolve no metadata for it, and orphan the slot forever.
            const previouslyInFile = componentsByFile.get(id)
            if (previouslyInFile) {
              for (const oldClass of previouslyInFile) {
                if (classNamesInFile.has(oldClass)) continue
                const staleKey = `${id}@${oldClass}`
                dropUpdate(staleKey)
                hmrResourceUrls.delete(staleKey)
                liveComponents.delete(staleKey)
                debugHmr('pruned stale cache entries for %s', staleKey)
              }
            }

            componentsByFile.set(id, classNamesInFile)
            if (result.hasComponentWithoutHmr) filesWithoutHmr.add(id)
            else filesWithoutHmr.delete(id)
            for (const className of classNamesInFile) {
              debugHmr('registered: %s -> %s', id, className)
            }

            // Hand the endpoint the templates and stylesheets (template
            // `<link>`s included) of each component. Without them the first
            // update of each component would compile once to learn its
            // `templateUrl` and `styleUrls` and again for its `<link>`s.
            if (watchMode && !pluginOptions.jit) {
              for (const component of result.hmrComponents) {
                const componentId = `${id}@${component.className}`
                const urls: ResourceUrls = {
                  templateUrls: component.templateUrl != null ? [component.templateUrl] : [],
                  styleUrls: component.styleUrls,
                }
                hmrResourceUrls.set(componentId, urls)
                const added: ComponentContent = {
                  fingerprint: component.fingerprint,
                  resources: resourceTexts(id, urls, plainResources(resources)),
                  inlineStyles: plainResources(resources).processedStyles ?? [],
                }
                const served = servedHmrUpdates.get(componentId)
                const isOther = served?.content && !mergeContent(served.content, added).isSame
                // The files have changed since the last update. It would undo that.
                if (isOther && served.compiledAt < startedAt) servedHmrUpdates.delete(componentId)
                // It can also have an edit from after this one was begun. The other pages have it
                // with that, so that none is sent when the watcher reports the edit.
                const isBehind = isOther && served.compiledAt >= startedAt
                const update = updateOf(componentId)
                // Another page can still have it from before an edit that is not dispatched yet.
                const live = liveComponents.get(componentId)
                liveComponents.set(componentId, {
                  ...live,
                  ...mergeContent(live, added).merged,
                  loaded: mergeContent(live?.loaded, added).merged,
                  compiledAfter,
                  ...((update > compiledAfter || isBehind) && { outdatedBy: update }),
                })
              }
            }

            // Cache the whole-file fingerprint for cheaply checking whether
            // anything besides template/styles changed. The transform takes
            // it from its own parse when `hmr` is on; otherwise (`server.hmr`
            // is off) no class was compiled for HMR and nothing is left out. A
            // build has no updates to check, so it is spared the parse.
            //
            // Only the class names travel between saves, not the decorators:
            // the new source is read through its own `@angular/core` imports,
            // and a change that could find a different decorator (an import) is
            // outside the left-out values, so it already makes the two
            // fingerprints differ.
            if (watchMode) {
              componentFingerprintCache.set(
                id,
                result.hmrFingerprint ??
                  componentHmrFingerprint(code, id, [...classNamesInFile]).fingerprint,
              )
            }
          }

          // tsdown's cjs declaration pass: keep the source, so the declaration
          // generator after us reads it, not the compiled code.
          if (tsdownCjsDtsPass) return

          if (importsJitCompiler) return prependJitCompilerImport(result.code, result.map)
          return {
            code: styleContext.assets?.apply(result.code) ?? result.code,
            map: result.map ?? null,
          }
        }),
      },
      // Vite calls this for every watcher event, before `handleHotUpdate`.
      // `handleHotUpdate` is skipped when `server.hmr` is false (always under
      // Vitest), so the caches must be cleared here too, or a watch re-run
      // reads the old template or stylesheet.
      watchChange(id, change) {
        if (change?.event !== 'delete') {
          onWatchedTsconfigChange(id, (message) => this.warn(message))
        }
        invalidateCachedFile(id, change?.event === 'update')
        // Also the files compiled from the changed one. `handleHotUpdate` only
        // does that for an edit, not for a new or a deleted file. The
        // module-graph edge of a reader to it (see `addScriptDepEdges`) only
        // makes Vite soft-invalidate one whose code still imports the file: it
        // would serve the old transform with fresh import URLs. Vite runs this
        // hook before it invalidates the file's modules, which keeps a reader
        // hard-invalidated.
        const isHandled = change?.event === 'update' && resolvedConfig?.server?.hmr !== false
        if (viteServer && !isHandled) {
          const readers = [...readersOf(id)]
          invalidateModules(readers, viteServer)
          renewComponents(serversWith([normalizePath(id), ...readers], viteServer))
        }
      },
      // Vitest can keep what it has transformed on disk (its `fsModuleCache`,
      // by default since 5.1), by the text of each file and the config. What a
      // file is compiled from besides, such as its template or a constant of
      // another file, is only known afterwards: such files are not kept. The
      // module of a style in JIT is one, too.
      //
      // In a Vitest `test.projects` entry, the project's server does not
      // watch: only Vitest's root server does, and it does not hold this
      // plugin, so `watchChange` above never runs. Listen to that watcher,
      // and watch resources with it (see `watchFile`): it only watches its
      // own root, and a resource may lie outside it.
      configureVitest({ vitest, ...context }: VitestPluginContextLike) {
        const defineCacheKeyGenerator =
          context.defineCacheKeyGenerator ?? context.experimental_defineCacheKeyGenerator
        defineCacheKeyGenerator?.(({ id, sourceCode }) => {
          const isCompiled =
            ANGULAR_TS_REGEX.test(id) &&
            !NODE_MODULES_REGEX.test(id) &&
            !isDtsFile(id) &&
            reasonsToCompile(sourceCode).isCompiled
          return !isCompiled && !JIT_STYLE_REGEX.test(id) && outputKeyForVitest()
        })

        const watcher = vitest.vite?.watcher
        // Without projects, this plugin is on the root server already.
        if (!watcher || vitest.vite === viteServer) return
        vitestRootWatcher = watcher
        watchedFiles.clear()
        fileNames.follow(watcher, vitest.vite?.config?.root ?? workspaceRoot)
        for (const event of ['change', 'add', 'unlink']) {
          watcher.on(event, (file: string) => {
            invalidateCachedFile(file, event === 'change')
            if (viteServer) invalidateModules(readersOf(file), viteServer)
          })
        }
      },
      async handleHotUpdate(ctx) {
        if (isModuleByOtherName(ctx)) return ctx.modules
        // Before any branch, and with `liveReload` off too: whatever reload
        // follows must compile the files that read this one again.
        const { readers, servers } = dropCompiled(ctx.file, ctx.server)
        const file = normalizePath(ctx.file)
        const isCompiled = readers.length > 0 || pluginOptions.jit || ANGULAR_TS_REGEX.test(file)
        const { isRewritten, setTold } = await fileChanges.add(file, isCompiled, ctx.server)
        if (isRewritten) dropAgain(file, ctx.server)
        const modules = pluginOptions.liveReload
          ? await updatePage(ctx)
          : modulesWithoutReload(ctx.file, ctx.modules)
        setTold()
        // Vite does it for the modules that are left.
        const isComplete = modules.length > 0 && modules.length === ctx.modules.length
        if (!isComplete) {
          for (const server of serversWith([file], ctx.server)) {
            if (!servers.includes(server)) reloadServer(server, [file])
          }
        }
        return modules
      },
    }
  }

  // The names of all watched files by their directory, for the events that come together: to list
  // them for each one takes seconds after a change of branch.
  let watchedNames: Record<string, string[]> | undefined

  /**
   * Whether the edited script has a module, but by its other name (see `RootNames`). Vite watches the
   * file by the name of the module, so there is an event for that, too, which updates the page.
   *
   * `updatePage` has to see the events of all other files: it gives a template a module by each name,
   * as Vite reloads the page for an `.html` file without one.
   */
  function isModuleByOtherName({ file, modules, server }: HmrContext): boolean {
    if (modules.length > 0 || !SCRIPT_REGEX.test(file)) return false
    const otherName = rootNames?.other(normalizePath(file))
    if (!otherName || !server.moduleGraph.getModulesByFile(otherName)?.size) return false
    // But it only does so once it has loaded the module.
    if (!watchedNames) {
      watchedNames = server.watcher.getWatched()
      setImmediate(() => (watchedNames = undefined))
    }
    return !!watchedNames[resolve(dirname(otherName))]?.includes(basename(otherName))
  }

  /**
   * Drops what was compiled from the edited file `id`. Returns the modules that read it, and the
   * servers that have one of them, which are told.
   */
  function dropCompiled(id: string, server: ViteDevServer) {
    invalidateCachedFile(id, true)
    const file = normalizePath(id)
    const readers = [...readersOf(file)]
    invalidateModules(readers, server)
    renewComponents(serversWith([file, ...readers], server))
    const servers = serversWith(readers, server)
    for (const ssr of servers) reloadServer(ssr, [file, ...readers])
    return { readers, servers }
  }

  /** Drops what was compiled from `file` since its event, as Vite and the plugin did then. */
  function dropAgain(file: string, server: ViteDevServer): void {
    for (const { moduleGraph } of Object.values(server.environments ?? {})) {
      moduleGraph.onFileChange(file)
    }
    dropCompiled(file, server)
  }

  /**
   * With `liveReload: false`: `modules` of a changed file, without the ones that
   * Vite would reload the page for. An `.html` file keeps them, as Vite reloads
   * for one without modules, but accepts the update, see `updatePage`.
   */
  function modulesWithoutReload<T extends ModuleNode | EnvironmentModuleNode>(
    file: string,
    modules: T[],
  ): T[] {
    return modules.filter((mod) => {
      if (!reloadsPage(mod)) return true
      if (!file.endsWith('.html')) return false
      if ('_clientModule' in mod) markModuleSelfAccepting(mod as ModuleNode)
      else (mod as EnvironmentModuleNode).isSelfAccepting = true
      return true
    })
  }

  /**
   * Handles files that are created and deleted. Vite calls `handleHotUpdate`
   * only for edits, and not at all in a plugin with this hook.
   */
  function fileEventsPlugin(): Plugin {
    return {
      name: '@oxc-angular/vite-file-events',
      apply: 'serve',
      async hotUpdate({ type, file, modules, server }) {
        // Once, not in each environment.
        if (type === 'update' || this.environment.name !== 'client') return
        if (type === 'create') fileChanges.addCreated()
        else if (readersOf(file).size > 0) fileChanges.addMissing(file)
        // Any file may be the one that an error is about, as for Vite when an
        // import could not be resolved.
        const failedUpdates = type === 'create' ? [...updateErrors.keys()] : []
        const mayFixPage =
          type === 'create' && (failedFiles.size > 0 || mayFixJitResource(file, true, server))
        const readers = [...readersOf(file)]
        for (const ssr of serversWith(readers, server)) reloadServer(ssr, readers)
        const isRead = type === 'create' && readers.length > 0
        const { isRewritten, setTold } = await fileChanges.add(file, isRead, server)
        if (isRewritten) dropAgain(file, server)
        if (!pluginOptions.liveReload) {
          modules = modulesWithoutReload(file, modules)
        } else if (
          scriptDepReaders.has(file) ||
          mayFixPage ||
          modules.some((mod) => isImportedScript(mod, file))
        ) {
          debugHmr('%s of %s: triggering full reload', type, file)
          if (scriptDepReaders.has(file)) dropUpdatesOf(readers)
          reloadPage(server)
        } else {
          if (await updateResourceOwners(file, server)) {
            // As for an edited template, see `updatePage`.
            if (TEMPLATE_REGEX.test(file) && !modules.some((mod) => mod.id === file)) {
              const mod = await addTemplateModule(this.environment.moduleGraph, file)
              if (mod) modules.push(mod)
            }
            for (const mod of modules) if (mod.id === file) mod.isSelfAccepting = true
          }
          retryUpdates(failedUpdates, server)
          // As for an edited file, see `updateOrReload`.
          if (modules.some((mod) => endsAtComponent(mod))) {
            reloadPage(server)
          }
        }
        setTold()
        return modules
      },
    }
  }

  /**
   * Reloads the page when a file that an `import.meta.glob` finds is created or
   * deleted, and Vite would end at a component, see `endsAtComponent`. Vite adds
   * the module with the glob in a hook of its own, so this one is after that.
   */
  function globPlugin(): Plugin {
    return {
      name: '@oxc-angular/vite-glob',
      apply: 'serve',
      hotUpdate: {
        order: 'post',
        handler({ type, file, modules, server }) {
          if (type === 'update' || this.environment.name !== 'client') return
          const ends = (mod: EnvironmentModuleNode) =>
            mod.file !== file && (componentsByFile.has(mod.id ?? '') || endsAtComponent(mod))
          if (pluginOptions.liveReload && modules.some(ends)) {
            debugHmr('%s of %s, which a glob finds: triggering full reload', type, file)
            reloadPage(server)
          }
        },
      },
    }
  }

  /**
   * Augment library `.d.ts` files with Angular's Ivy type declarations.
   *
   * Vite/Rolldown don't emit declarations themselves: a separate generator
   * (rolldown-plugin-dts, tsdown, `@rollup/plugin-typescript`,
   * vite-plugin-dts) writes the base `.d.ts`. This plugin splices the static
   * `ɵfac`/`ɵcmp`/… members collected in `transform` into them, so consumers
   * get full template type-checking.
   *
   * Like ngtsc, each declaration file only gets the members of its own source
   * module (ngtsc keys them by source file and class node, never by name:
   * compiler-cli/src/ngtsc/transform/src/declaration.ts
   * `DtsTransformRegistry` / `IvyDeclarationDtsTransform`):
   * - bundled declarations (rolldown-plugin-dts, tsdown): each `.d.ts` module
   *   in `transform`, before the bundler merges and renames them, like
   *   ng-packagr's rolldown flattening of the per-file ngtsc output;
   * - `.d.ts` assets (`emitFile`) in `generateBundle`, and files the
   *   generator writes itself in `writeBundle`, both matched to their source
   *   by their declaration map, else by one layout per output dir, as tsc
   *   lays them out (`matchDtsSources`);
   * - tsdown's `.d.cts`, from a separate pass without user plugins, by adding
   *   a collect-only instance of this plugin to that pass.
   * The declaration map is kept in step each time.
   *
   * Only active in `compilationMode: 'partial'` (library) builds.
   */
  function dtsPlugin(): Plugin {
    // tsdown generates the declarations (the `transform` hook covers them).
    let tsdownOwnsDts = false
    // A tsdown build, and whether tsdown called our `tsdownConfig` hook
    // (tsdown < 0.21.9 has no plugin hooks).
    let inTsdown = false
    let tsdownHooks = false
    // Disk passes run one after another, never at the same time.
    let diskPass: Promise<void> = Promise.resolve()
    const warnedDirs = new Set<string>()

    function declarationsOf(sourceId: string): DtsClassDeclaration[] | undefined {
      return collectedDtsDeclarations.get(sourceId)?.map((d) => ({ ...d, sourceFile: sourceId }))
    }

    function graphTsIds(context: { getModuleIds?: () => IterableIterator<string> }): string[] {
      return [...(context.getModuleIds?.() ?? transformedTsIds)].filter(isProjectTsSource)
    }

    /** Augment the declaration files a generator wrote itself under `dirs`. */
    async function augmentOnDisk(
      dirs: string[],
      root: string,
      written: Map<string, string>,
      sourceIds: string[],
      warn: (message: string) => void,
    ): Promise<void> {
      const caseSensitive = useCaseSensitiveFileNames()
      for (const dir of dirs) {
        // Never rewrite the project's own `.d.ts` sources.
        if (isSameOrAncestor(dir, root)) continue
        const files: Array<{ file: string; code: string; fileName: string; mapSource?: string }> =
          []
        for (const file of await findDtsFiles(dir)) {
          const code = await readFile(file, 'utf-8')
          // A chunk of this bundle as written: `transform` did it.
          if (written.get(file) === code) continue
          const mapSource = dtsMapSource(code, file, (ref) =>
            readTextFile(resolve(dirname(file), ref)),
          )
          files.push({ file, code, fileName: relative(dir, file), mapSource })
        }
        if (files.length === 0) continue

        const sources = matchDtsSources(files, sourceIds, caseSensitive)
        if (!sources.some(Boolean) && !warnedDirs.has(dir)) {
          warnedDirs.add(dir)
          warn(
            `No declaration file under ${dir} could be matched to its source file, so none ` +
              `got Angular's type members. ` +
              (files.some((f) => f.mapSource !== undefined)
                ? `Their declaration maps name no source file of this build.`
                : `Turn on \`declarationMap\` for an exact match.`),
          )
        }
        for (const [i, { file, code }] of files.entries()) {
          const sourceId = sources[i]
          const declarations = sourceId && declarationsOf(sourceId)
          if (!declarations) continue
          const result = injectDtsFile(code, declarations, file, (ref) =>
            readTextFile(resolve(dirname(file), ref)),
          )
          if (!result) continue
          await writeFile(file, result.code)
          if (result.map) await writeFile(resolve(dirname(file), result.map.ref), result.map.json)
        }
      }
    }

    // The extra plugins for tsdown's cjs declaration pass: a fresh instance
    // with the same options that only collects declarations, ahead of
    // rolldown-plugin-dts (which then replaces each source with a stub).
    function tsdownCjsDtsPlugins(): Plugin[] {
      return angular({ ...options, [TSDOWN_CJS_DTS]: true } as PluginOptions).filter(
        (plugin) => plugin.name === '@oxc-angular/vite' || plugin.name === '@oxc-angular/vite-dts',
      )
    }

    const plugin: Plugin & TsdownPluginHooks = {
      name: '@oxc-angular/vite-dts',
      enforce: 'post',
      // Before rolldown-plugin-dts's fake-js transform (normal order), which
      // turns each `.d.ts` module into code to bundle.
      transform: {
        order: 'pre',
        filter: {
          id: { include: DTS_REGEX, exclude: /[\\/]node_modules[\\/]|^\0/ },
        },
        async handler(code, id) {
          if (pluginOptions.compilationMode !== 'partial') return
          for (const sourceId of dtsSourceCandidates(id)) {
            // A hand-written `.d.ts` has no source module.
            if (!this.getModuleInfo(sourceId)) continue
            // An entry `.d.ts` can come before its source's transform ends.
            if (!collectedDtsDeclarations.has(sourceId)) await this.load({ id: sourceId })
            const declarations = declarationsOf(sourceId)
            if (!declarations) return
            // The map lets the bundler chain the declaration map through us.
            const result = injectDtsDeclarationsWithIdentityMap(code, declarations, id)
            return result.map ? { code: result.code, map: result.map } : undefined
          }
        },
      },
      generateBundle(outputOptions, bundle) {
        if (pluginOptions.compilationMode !== 'partial') return
        if (collectedDtsDeclarations.size === 0) return
        const outDir =
          outputOptions.dir ?? (outputOptions.file ? dirname(outputOptions.file) : undefined)

        // Declaration chunks (rolldown-plugin-dts, tsdown) were done per
        // module in `transform`; only `emitFile` assets are left.
        const files = Object.values(bundle).flatMap((file) => {
          if (file.type !== 'asset' || !isDtsFile(file.fileName)) return []
          const code = assetText(file.source)
          const dir = posix.dirname(file.fileName)
          const mapAsset = (ref: string) => {
            const asset = bundle[posix.join(dir, ref)]
            return asset?.type === 'asset' ? asset : undefined
          }
          const readMap = (ref: string) => {
            const asset = mapAsset(ref)
            return asset && assetText(asset.source)
          }
          const mapSource = outDir
            ? dtsMapSource(code, resolve(outDir, file.fileName), readMap)
            : undefined
          return [{ file, code, fileName: file.fileName, mapSource, mapAsset, readMap }]
        })
        const sources = matchDtsSources(files, graphTsIds(this), useCaseSensitiveFileNames())

        for (const [i, { file, code, mapAsset, readMap }] of files.entries()) {
          const sourceId = sources[i]
          const declarations = sourceId && declarationsOf(sourceId)
          if (!declarations) continue
          const result = injectDtsFile(code, declarations, file.fileName, readMap)
          if (!result) continue
          file.source = result.code
          const map = result.map && mapAsset(result.map.ref)
          if (map) map.source = result.map!.json
        }
      },
      // Generators like vite-plugin-dts write their files in their own
      // `writeBundle`. `order: 'post'` puts this pass after them, also in
      // plain Rolldown, where `enforce` does nothing.
      writeBundle: {
        order: 'post',
        sequential: true,
        handler(outputOptions, bundle) {
          if (pluginOptions.compilationMode !== 'partial' || tsdownCjsDtsPass || tsdownOwnsDts)
            return
          // An older tsdown that doesn't tell us whether it writes declarations.
          if (inTsdown && !tsdownHooks) return
          if (collectedDtsDeclarations.size === 0) return

          const outDir =
            outputOptions.dir ?? (outputOptions.file ? dirname(outputOptions.file) : undefined)
          const dirs: string[] = []
          if (outDir) dirs.push(resolve(outDir))
          // vite-plugin-dts writes to `build.outDir`, which `output.dir` may not be.
          const root = resolvedConfig?.root ?? workspaceRoot
          const viteOutDir = this.environment?.config.build.outDir ?? resolvedConfig?.build.outDir
          if (viteOutDir) dirs.push(resolve(root, viteOutDir))
          // A dir inside another one is scanned with it.
          const scanDirs = [...new Set(dirs)].filter(
            (dir, _, all) => !all.some((other) => other !== dir && isSameOrAncestor(other, dir)),
          )

          const written = new Map<string, string>()
          if (outDir) {
            for (const file of Object.values(bundle)) {
              if (file.type === 'chunk' && isDtsFile(file.fileName)) {
                written.set(resolve(outDir, file.fileName), file.code)
              }
            }
          }

          const sourceIds = graphTsIds(this)
          const warn = (message: string) => this.warn(message)
          const pass = diskPass.then(() => augmentOnDisk(scanDirs, root, written, sourceIds, warn))
          diskPass = pass.catch(() => {})
          return pass
        },
      },
      // tsdown builds a cjs format's `.d.cts` in a separate pass without user
      // plugins. Add our own plugins to that pass through `inputOptions`.
      // tsdown < 0.21.9 has no such hook: its `.d.cts` stays without members.
      async tsdownConfig(config) {
        tsdownHooks = true
        if (pluginOptions.compilationMode !== 'partial' || tsdownCjsDtsPass) return
        await wrapTsdownInputOptions(config, tsdownCjsDtsPlugins)
      },
      tsdownConfigResolved(config) {
        tsdownHooks = true
        if (config.dts) tsdownOwnsDts = true
      },
      options(inputOptions) {
        if (hasTsdownPlugin(inputOptions.plugins)) inTsdown = true
      },
    }
    return plugin
  }

  const scripts = {
    // In dev, the entry of a worker has a query.
    include: /\.[cm]?tsx?(?:\?|$)/,
    exclude: [NODE_MODULES_REGEX, DTS_REGEX],
  }
  return [
    replacementsPlugin,
    angularPlugin(),
    // tsdown only wants the declarations of that pass.
    !tsdownCjsDtsPass && nativeDecoratorsPlugin(nativeDecorators, scripts),
    !pluginOptions.jit &&
      pluginOptions.compilationMode !== 'partial' &&
      // These libraries need the compiler that `platformBrowserDynamic` brings.
      !options.linkerExclude?.length &&
      bootstrapPlugin(scripts),
    fileEventsPlugin(),
    globPlugin(),
    dtsPlugin(),
    angularLinkerPlugin({
      angularVersion: (root) =>
        rolldownBuild ? pluginOptions.angularVersion : angularVersionFor(root),
      // Like the Angular CLI: `scripts` maps workspace code (such as a linked
      // workspace library), and node_modules code also needs `vendor`.
      sourcemap: pluginOptions.sourceMap,
      thirdPartySourcemaps: pluginOptions.vendorSourceMap,
      partial: pluginOptions.compilationMode === 'partial',
      jit: pluginOptions.jit,
      staticDependencies: hasStaticDependencies,
      exclude: options.linkerExclude,
    }),
    jitPlugin({
      inlineStylesExtension: pluginOptions.inlineStylesExtension,
      loadStyle: (plugin, id, stylePath, inline) =>
        trackCompilation(id, () => loadJitStyle(plugin, id, stylePath, inline)),
      checkTemplate: checkJitTemplate,
    }),
    loadsJitCompiler && jitCompilerPlugin(() => workspaceRoot),
    serverEnvironmentPlugin({ partial: pluginOptions.compilationMode === 'partial' }),
    // The app that uses a library optimizes it, and sets `ngDevMode` and the like, as with
    // ng-packagr.
    pluginOptions.compilationMode !== 'partial' &&
      buildOptimizerPlugin({
        jit: pluginOptions.jit,
        sourcemap: pluginOptions.sourceMap,
        thirdPartySourcemaps: pluginOptions.vendorSourceMap,
      }),
    cspNoncePlugin(),
    styleAssetsPlugin(),
    pluginOptions.compilationMode !== 'partial' && lazyRoutesPlugin(),
    ssrManifestPlugin({
      ssrEntry: options.ssrEntry,
      inlineCriticalCss: options.inlineCriticalCss,
      outputMode: options.outputMode,
      prerender: options.prerender,
      zoneless: options.zoneless,
    }),
    asyncDownlevelPlugin({
      zoneless: options.zoneless,
      sourcemap: pluginOptions.sourceMap,
      partial: pluginOptions.compilationMode === 'partial',
    }),
    // The last one: a build that fails for another reason does not wait for the check.
    ...(options.typeCheck
      ? typeCheckPlugin(() => ({
          tsconfig: appProject(
            appTsconfigPath(resolvedConfig) ??
              join(resolvedConfig?.root ?? workspaceRoot, 'tsconfig.json'),
          ),
          // The Angular CLI and ng-packagr set the options of source maps themselves. A tsconfig of
          // `ng generate library` has this one without `sourceMap`, which is an error (TS5051).
          args: ['--inlineSources', 'false'],
          angularVersion: pluginOptions.angularVersion,
          fileReplacements: replacementsPlugin?.compilerReplacements(),
          jit: pluginOptions.jit,
          templateTransform: options.templateTransform,
        }))
      : []),
  ].filter(Boolean) as Plugin[]
}

/** The tsdown plugin hooks `dtsPlugin` uses (Vite and Rolldown ignore them). */
interface TsdownPluginHooks {
  tsdownConfig?: (config: Record<string, unknown>) => Promise<void>
  tsdownConfigResolved?: (config: { dts?: unknown }) => void
}

type TsdownInputOptions = (
  this: unknown,
  options: { plugins?: unknown },
  format: unknown,
  context?: { cjsDts?: boolean },
) => unknown

type TsdownMergeConfig = (defaults: object, ...overrides: object[]) => unknown

/**
 * Make a tsdown config's `inputOptions` add `plugins()` to the cjs
 * declaration pass (`{ cjsDts: true }`), then apply the user's own
 * `inputOptions` as tsdown would: a function is called, an object is merged
 * with tsdown's own `mergeConfig` (the merge its `mergeUserOptions` does,
 * whose rules differ between versions). When that can't be loaded, an object
 * is left alone and the `.d.cts` gets no members. Wraps only once, also when
 * one config object is built twice.
 */
async function wrapTsdownInputOptions(
  config: Record<string, unknown>,
  plugins: () => Plugin[],
): Promise<void> {
  const user = config.inputOptions as
    | (TsdownInputOptions & { [TSDOWN_WRAPPED]?: true })
    | Record<string, unknown>
    | undefined
  if (typeof user === 'function' && user[TSDOWN_WRAPPED]) return
  let mergeConfig: TsdownMergeConfig | undefined
  if (user && typeof user === 'object') {
    mergeConfig = await loadTsdownMergeConfig(
      typeof config.cwd === 'string' ? config.cwd : process.cwd(),
    )
    if (!mergeConfig) return
  }
  const wrapped: TsdownInputOptions & { [TSDOWN_WRAPPED]?: true } = async function (
    options,
    format,
    context,
  ) {
    if (context?.cjsDts) options.plugins = [plugins(), options.plugins]
    if (typeof user === 'function')
      return (await user.call(this, options, format, context)) ?? options
    return user && mergeConfig ? mergeConfig(options, user) : options
  }
  wrapped[TSDOWN_WRAPPED] = true
  config.inputOptions = wrapped
}

/** `mergeConfig` of the tsdown that `cwd` resolves, or `undefined`. */
async function loadTsdownMergeConfig(cwd: string): Promise<TsdownMergeConfig | undefined> {
  try {
    const entry = createRequire(resolve(cwd, 'package.json')).resolve('tsdown/config')
    const { mergeConfig } = (await import(/* @vite-ignore */ pathToFileURL(entry).href)) as {
      mergeConfig?: unknown
    }
    return typeof mergeConfig === 'function' ? (mergeConfig as TsdownMergeConfig) : undefined
  } catch {
    return undefined
  }
}

/** Whether a Rolldown `plugins` option holds one of tsdown's own plugins. */
function hasTsdownPlugin(plugins: unknown): boolean {
  if (Array.isArray(plugins)) return plugins.some(hasTsdownPlugin)
  const name = (plugins as { name?: unknown } | null | undefined)?.name
  return typeof name === 'string' && name.startsWith('tsdown:')
}

/** Whether `dir` is `target` or one of its parents. */
function isSameOrAncestor(dir: string, target: string): boolean {
  const rel = relative(dir, target)
  return !(rel === '..' || rel.startsWith(`..${sep}`) || isAbsolute(rel))
}

/** The text of a bundle asset's `source`. */
function assetText(source: string | Uint8Array): string {
  return typeof source === 'string' ? source : Buffer.from(source).toString('utf-8')
}

/** The text of a file, or `undefined` when it can't be read. */
function readTextFile(file: string): string | undefined {
  try {
    return readFileSync(file, 'utf-8')
  } catch {
    return undefined
  }
}

export { angular as default }
