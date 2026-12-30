# Changelog

## 0.1.1 - 2026-12-30

- Made production builds smaller: a component lists the directives and pipes that its template uses, as `ngc` writes them, so that the bundle does not have the others of an NgModule or of a list in `imports`. If your app compiles templates at run time that use NgModules, set `define: { ngJitMode: 'true' }`.
- Dropped `async` functions that nothing uses from the bundles of apps with zone.js.
- Started the first type check of the dev server after the page has loaded, so that `typeCheck` does not slow the page down.
- Made the dev server faster: it compiles the template of each component once, not twice. The compiler has the option `hmrTemplateCode: false` for this.
- Made the scoping of component styles a little faster.
- Used `tsconfig.app.json` for `typeCheck` when `tsconfig.json` has only references. Before, this was an error.
- Fixed builds with Sass that never ended when the project has another copy of Vite than the plugin.
- Fixed `Cannot access 'X' before initialization` in the dev server for two files that import each other, such as a component and its NgModule, or a child that injects its parent and a parent with `@ViewChild(Child)`.

## 0.1.0 - 2026-12-30

`^0.0.48` does not include this version. Set the range to `^0.1.0`. [Upgrading from 0.0.x](https://github.com/voidzero-dev/oxc-angular-compiler/blob/main/napi/angular-compiler/README.md#upgrading-from-00x) has the steps.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/speed-0.1.0-dark.svg">
  <img src=".github/assets/speed-0.1.0-light.svg" width="860" alt="Bar chart: in seven open source Angular projects, oxc-ngc checks the types 17 to 23 times faster than ngc. In four of them, vite build is 2.6 to 7.7 times faster than ng build. For PeerTube in 41 languages it is 1.8 times faster, and for Bitwarden 16 times faster than webpack.">
</picture>

### Breaking changes

- Failed the build on mistakes in decorators that compiled silently before, as `ngc` does. Among them are a component without a template (NG2001) or in two NgModules (NG6007), `imports` with `standalone: false` (NG2010), and a class that an NgModule can't declare, import or export (NG6001 to NG6003). Fix the class, most likely in a spec or story file.
- Failed the build on template syntax that the installed Angular does not have yet (NG5002), as `ngc` does, such as `n++` before Angular 22.3 or `[...list]` before 21.1. Update Angular, or write it in another way.
- Failed the build on Sass errors in component styles, and on `angularCompilerOptions` that contradict each other or have unknown values (NG4002 to NG4005). Fix the stylesheet or the tsconfig.
- Replaced `platformBrowserDynamic()` by `platformBrowser()`, as the Angular CLI does, so that the app does not contain the Angular compiler. If yours compiles templates at run time, add `import '@angular/compiler'` as the first line of `src/main.ts`.
- Used the `angularCompilerOptions` of the tsconfig, as `ngc` and `ng build` do, unless `angular()` has an option of the same name. With `strictInjectionParameters: true`, which `ng new` writes, a constructor parameter without a token now fails the build (NG2003): give it a class as its type, or add `@Inject(TOKEN)`.
- Kept `light-dark()` in the global styles of a build, as the Angular CLI does, where Vite rewrote it for older browsers. Browsers before Chrome 123, Firefox 120 and Safari 17.5 get no colour from it: if you need them, set `css.lightningcss.exclude` to `0`. Other new syntax in minified component styles is rewritten for the browsers of `build.cssTarget`, as in global styles.
- Prerendered the routes with `RenderMode.Prerender` in a server build, which runs the app at build time. Set `prerender: false` to render them on request instead.
- Rendered the pages in dev with the `reqHandler` of `src/server.ts` when that is the input of a server environment. Set the input only for builds to keep client rendering.
- Bundled Angular and the packages that depend on it into the server build. List the packages that Node.js should load itself in `ssr.external`, but no Angular packages or libraries, which need the linker: the plugin warns about them.
- Inlined the critical CSS of `index.csr.html`, the page of routes with `RenderMode.Client`, and loaded its stylesheets with an inline script, as in rendered pages. If your Content Security Policy blocks inline scripts, set `ngCspNonce` or `inlineCriticalCss: false`.
- Ran inline `styles` and the `<style>` elements of templates through Vite: PostCSS, and with `inlineStylesExtension` Sass or Less. If you use one of these, check how those components look.
- Refused a library that needs a newer Angular than the app has. Update Angular, or use an older version of the library. An old `angularVersion` in the Vite config has the same effect, and a warning names it: remove it.
- Kept code behind `ngDevMode` in library builds with `compilationMode: 'partial'`, and failed them with NG3003 when a template uses a class whose file imports the component back, and the compiler would have to add the import of that class. Compare your package with its last release before you publish it.
- Changed `@oxc-angular/vite/api`: what can't be read from another file, such as an imported `selector`, is in `warnings`, no longer in `errors`, so check both. Unknown values of `encapsulation`, `changeDetection` and `compilationMode` throw (write `'Emulated'`, not `'emulated'`), error positions are string indexes, no longer bytes, `extractComponentMetadataSync` leaves out a `changeDetection` that is not set, and JIT output imports inline styles as `angular:jit:style:inline;…`.

### New

- Added `oxc-ngc`, a command that type-checks a project and its templates like `ngc --noEmit`, also with `--watch`, for Angular 19 to 22. TypeScript 7 decides the types, so a few results differ from `ngc`.
- Added the option `typeCheck`, off by default: type errors in the terminal and over the page in dev, and as a failed `vite build`. `@oxc-angular/vite/type-check` has the same check for other tools.
- Added a guide for the migration from the Angular CLI, and a skill with which a coding agent does it.
- Added the options `outputMode` (`'server'` or `'static'`, for prerendering), `strictStandalone`, `compileNonExportedClasses`, `onlyExplicitDeferDependencyImports`, `legacyOptionalChaining`, `i18nNormalizeLineEndingsInICUs` and `i18nPreserveWhitespaceForLegacyExtraction`.
- Added module preloads for the lazy routes of rendered and prerendered pages (`@angular/ssr` 19.1 and later, client and server built in one run), as in the Angular CLI.
- Added critical CSS for the pages of an app without a server with `inlineCriticalCss: true`, which needs the package `beasties`.
- Added warnings for `@apply` and other at-rules of Tailwind CSS that are left in component styles, and for a list like `export const Shared = [forwardRef(() => [A, B])]`, whose classes a component of another file does not get.
- Supported hot updates with Angular 19.0.1 to 19.2, and for a `template`, `templateUrl` or style field that is added, removed or switched.
- Compiled component styles with Sass, Less and PostCSS in tsdown and plain Rolldown builds, and read their tsconfig.
- Declared the license as `MIT AND Apache-2.0`, since the packages contain the type checker tsrs and code ported from TypeScript, and added the license texts to the packages, also those of all Rust crates in the native packages.

### Fixes

- Fixed recursive standalone components that did not render, `@let` in arrow functions, `@Optional()` on properties, and output for Angular 19 to 22.2 that used instructions of a newer version.
- Fixed relative `url()` in component styles, also in imported stylesheets: the files are emitted or inlined, and copies that you made by hand can go.
- Fixed `paths` and `baseUrl` of the tsconfig in the dev server and in Vitest: the option `tsconfig` now turns on Vite's `resolve.tsconfigPaths`, unless your config sets it or an entry of `paths` ends in `.d.ts`.
- Fixed packages in `optimizeDeps.exclude`, which the dev server did not link, so that the page stayed empty. To leave a package partial, use `linkerExclude`.
- Fixed `define` for `ngJitMode`, `ngDevMode` and `ngI18nClosureMode`, which had no effect in a production build, and `NODE_ENV=development` in an `.env` file, with which Angular was still built for production.
- Fixed SSR for a client whose page is not `index.html` in the root, such as `src/index.html`, also in dev.
- Fixed component styles with a rule that Lightning CSS can't read, such as `::ng-deep { … }` at the top level, which left the whole stylesheet unminified.
- Fixed `url(/logo.png)` in component styles for a file in `public` when Vite has another `base` than `/`.
- Fixed stale pages in dev after edits of shared Sass files, tokens, re-exported constants and JSON files, and Vitest 5 runs with an old template or stylesheet.
- Fixed paths that are spelled in another case than on the disk on Windows and macOS, where `fileReplacements` could do nothing, so that a production build contained the development environment.
- Fixed Sass deprecation warnings about the stylesheets of packages, which the Angular CLI does not show either, and error messages in dev for components that are deleted, as when another branch is checked out.
- Fixed `liveReload: false`, with which the page still reloaded after edits of scripts.
- Fixed crashes on deeply nested code and on inline templates of 256 KB or more, and source maps, which lead into the template now, and which differed between two builds of the same sources when component styles import files.
- Fixed imports that editors offered and that failed at run time (`@oxc-angular/vite/build-optimizer` and `@oxc-angular/vite/vite-plugin`).
- Updated Oxc to 0.165. Since this Oxc, a decorator on a parameter of an overload signature or of a class expression is an error, as in TypeScript (TS1206).

### Speed and size

- Checked types 17 to 23 times faster than `ngc --noEmit`, and built 2.6 to 7.7 times faster than the Angular CLI, with the type check, in the projects of the chart. PeerTube in all its 41 languages builds 1.8 times faster, with the plugin from the i18n guide. The web app of Bitwarden builds 16 times faster than with its webpack configuration.
- Made compilation faster: the plugin's part of a build of Bitwarden's 5,567 files takes 2.1 s of CPU time instead of 44.7 s. Small apps gain little, since most of their `vite build` is Vite's own work.
- Made apps that call `platformBrowserDynamic()` about 500 kB smaller, without the Angular compiler.
- Made the native packages bigger, mostly by the type checker, which they contain also without `typeCheck`: 33 MB instead of 14 MB on Linux x64.

<details>
<summary>Numbers and method of the comparison</summary>

| Type check          | `ngc --noEmit` | `oxc-ngc` |            |
| ------------------- | -------------: | --------: | ---------- |
| Artemis             |         49.7 s |     2.2 s | 23× faster |
| ThingsBoard         |         44.0 s |     2.0 s | 22× faster |
| Bitwarden web vault |         31.7 s |     1.6 s | 20× faster |
| SAP Spartacus       |         25.2 s |     1.5 s | 17× faster |
| PeerTube            |         21.0 s |     1.0 s | 22× faster |
| DSpace              |         20.2 s |     1.2 s | 17× faster |
| Angular Components  |         14.4 s |     0.6 s | 23× faster |

| Production build       | `ng build` | `vite build` |             |
| ---------------------- | ---------: | -----------: | ----------- |
| ThingsBoard            |    112.6 s |       27.7 s | 4.1× faster |
| Artemis                |     94.9 s |       21.9 s | 4.3× faster |
| SAP Spartacus          |     63.2 s |        8.2 s | 7.7× faster |
| PeerTube, 41 languages |     62.0 s |       34.2 s | 1.8× faster |
| PeerTube               |     35.4 s |       13.7 s | 2.6× faster |

| Production build, webpack project | `webpack` | `vite build` |            |
| --------------------------------- | --------: | -----------: | ---------- |
| Bitwarden web vault               |   304.1 s |       18.5 s | 16× faster |

- Median of three runs, one at a time, on 4 cores of an Intel Xeon at 2.1 GHz with 15 GB of memory, on Linux. Each run starts without caches. All ran on the same machine, but only those with 41 languages in turns: `ngc` and `ng build` ran some hours before `oxc-ngc` and `vite build`, and Bitwarden was built on the next day.
- The type checks use the tsconfig of the app: [Artemis](https://github.com/ls1intum/Artemis) at `950cc21` (Angular 22.3), [Bitwarden](https://github.com/bitwarden/clients) at `04bd9ba` (21.2), [SAP Spartacus](https://github.com/SAP/spartacus) at `2db8cb9` (21.2, from source), [ThingsBoard](https://github.com/thingsboard/thingsboard) 4.3.1.9 (20.3), [PeerTube](https://github.com/Chocobozzz/PeerTube) at `0f75cdc` (22.2), [DSpace](https://github.com/DSpace/dspace-angular) at `6249e1a` (20.3) and the dev app of [Angular Components](https://github.com/angular/components) at `f83e570` (22.4 next). Neither tool finds an error.
- Artemis and Bitwarden got one type annotation each, for TypeScript 7, and SAP Spartacus got quotes around one `url()`. Both sides use the changed code.
- `vite build` (Vite 8.3 or 8.4) runs with `typeCheck: true`, and the projects of the Angular CLI were migrated with the guide. The CLI builds Artemis without critical CSS and CSS source maps, which the Vite build does not make. Spartacus is built without its server. Both sides check the types: `ng build` uses esbuild and does that by default, and the webpack plugin of Angular always does.
- Bitwarden: `npm run build:oss` of its web app with `NODE_ENV=production`, which runs Babel and Terser, too. The Vite configuration was written for this comparison, with `emitDecoratorMetadata` off. Both builds have source maps, 30 MB of JavaScript, and the same login page.

</details>

## 0.0.48 - 2026-12-15

- Added critical CSS for server-rendered pages (`inlineCriticalCss`, on by default like the Angular CLI) for `@angular/ssr` 19 to 22.3, and shipped the SSR page as `index.csr.html` too, so `RenderMode.Client` routes work.
- Fixed the SSR manifest: asset sizes, placeholder text in your own files, and `@angular/ssr` 19.0.0–19.0.2.
- Passed Vite's `tsconfig`, else the root `tsconfig.json`, to the compiler, using the referenced project that includes each file (as `ng new` sets up).
- Namespaced CSS variables like Angular 22.1 (`--x`, `--global--x`).
- Reported NG2016 for base classes in other files, and added the `strictInjectionParameters` option (NG2003 for `@Injectable`) with a warning when it differs from the tsconfig.
- Matched ngtsc for constructors: `() => []` for an empty constructor, rest params, and JIT `ctorParameters` for every class (nested ones too), with no panic on enums.
- Matched Angular's templates: control instructions for static `formControlName` and `ngModel`, `ngNonBindable` with `<ng-template>`, `<ng-content>` and `i18n-*`, `[attr.x]` on `<ng-template>`, `<ng-template>` inside `<svg>`, errors for bindings to event attributes (`[attr.onclick]`), the `data-` prefix, HTML-escaped `{{ }}`, and Angular 19/20 output.
- Updated Oxc to 0.163 and other dependencies. Since this Oxc, U+200B and U+0085 between tokens are a parse error (TypeScript 6 accepts them).

## 0.0.47 - 2026-12-10

- Deferred standalone components, directives and pipes from packages and workspace libraries when they are used only in `@defer`, reading their `.d.ts` like ngtsc.
- Matched Angular's style encapsulation: nested rules under `::ng-deep`, an unclosed comment kept as text (no more panics at the end of a stylesheet), and keyframes scoped only where a rule starts with `@keyframes`.
- Fixed the Vite plugin: `fileReplacements` for every module and for imported values, linking partial declarations outside `node_modules`, async downleveled in dependencies for zone.js apps, `@angular/compiler` loaded in JIT mode, TypeScript stripped with the plugin's tsconfig, and Vite's `server.hmr` setting respected.
- Fixed source maps (columns inside copied code, line starts, JS line breaks, JIT), stale Vitest watch caches, and Vitest re-runs with `liveReload: false`.
- Matched Angular's template parser and errors: positions, counts and code frames, CRLF and escaped inline templates, BOM, void tags, comments, doctypes, tag and attribute names, escaped strings, and processing instructions.
- Updated Oxc to 0.162, napi-rs to 3.17.0, and other dependencies.

## 0.0.46 - 2026-11-26

- Failed like ngtsc on bad legacy animation event names, like `(@fade.typo)`, instead of turning them into DOM listeners.
- Kept regex literals that end in an escaped slash (`/^\//`) and escaped quotes when looking for `//` comments.
- Matched ngtsc for safe reads like `a?.[b()?.c]?.d`: calls in the guard run once, and temp variables come in the same order.
- Kept the SSR server entry's own imports first, so an entry that loads `@angular/compiler` first works.
- Made big templates compile faster: whitespace handling and several pipeline steps no longer slow down badly as templates grow.
- Updated Oxc to 0.160, and other dependencies.

## 0.0.45 - 2026-11-18

- Reported a known HTML element that is self closed, like ngtsc.
- Reported an empty event handler and a two-way binding that cannot be written to, matching ngtsc on each Angular version.
- Updated Oxc to 0.159, and other dependencies.

## 0.0.44 - 2026-11-13

- Supported `@boundary` blocks with `@error` (Angular 22.3): `let` aliases, `when` conditions, several `@error` blocks, `$error`/`$reset`, and nesting, in full and linked partial output.
- Supported `++`/`--` in event listeners and arrow functions (Angular 22.3), with Angular's errors for bad uses such as bindings, `a?.b++` or `5++`.
- Failed like ngtsc on i18n placeholders in or around `@boundary`/`@error`, and kept the parentheses in `(-count).toFixed()`.
- Matched ngtsc for `animate.*` and host `[@trigger]` bindings on each Angular version, including `ɵɵAnimationsFeature` for `animate.leave` on 20.2.0–20.3.0 and `[(animate.x)]` two-way bindings.
- Matched ngtsc host output: quoted keys and stripped brackets in partial host maps, `aria-*` bindings as attributes per version, NG5001 for empty `[]`/`()` keys from 21.2.8, no `__proto__` bindings, and `@HostBinding` reads through `this`.
- Fixed `hostDirectives`: the linker unwraps `forwardRef` and reads quoted keys, and aliased/namespace imports and string export names match ngtsc in partial output and `.d.ts`.
- Read more NgModule list entries like ngtsc: `forwardRef`, `dep['X']`, spreads, `let`/`var`/`const` lists, `ModuleWithProviders<T>`, and imports declared after the module.
- Added Ivy members to more `.d.ts` outputs: rolldown/tsdown chunks, `vite-plugin-dts`, `@rollup/plugin-typescript`, and plain `tsc` through the new `augmentDeclarations` (`@oxc-angular/vite/dts`); classes from other files come through a namespace import, and `.d.ts.map` stays in sync.
- Fixed SSR: `ngServerMode` per Vite environment (`vite build --app`), the built client `index.html` in the server build, `vite build --app --watch` rebuilds, and linking packages in `optimizeDeps.exclude`.
- Escaped non-ASCII text in generated strings like ngtsc, and stopped the linker from writing `changeDetection: 1` for Angular 19 to 21.
- Updated Oxc to 0.158, napi-rs to 3.16.2, and other dependencies.

## 0.0.43 - 2026-11-03

- Supported named `deferredImports` blocks (Angular 22.2), and kept native `?.` when linking v22 declarations.
- Defaulted the Vite plugin's `angularVersion` to the installed `@angular/core` version.
- Added `transformForBrowser`: TypeScript with Angular's settings, matching tsc, with async lowered for zone.js.
- Downleveled async/await for zone.js in the Vite plugin like the Angular CLI, and respected package `sideEffects` when marking top-level calls pure.
- Merged compile passes and moved more plugin logic to Rust.
- Closed many ngtsc output gaps: shared long strings and literals in the constant pool, implicit signal `debugName`, the sanitizers added in 22.0.1, dynamic host attribute values, project-wide `preserveWhitespaces`, and legacy i18n message ids.
- Fixed DI tokens: namespace-qualified and same-file interface/type-alias param types, string `@Inject` tokens, `@Attribute()` outside components, flag arrays in `useFactory`/`useClass` deps, and constructor overloads.
- Gave each `@defer` block its own deps function, lazy-loaded `forwardRef(() => X)` imports, deferred imports used only inside `@defer`, and emitted `ɵɵenableIncrementalHydrationRuntime` for incremental hydration.
- Fixed partial output and the linker: NgModule component scope, pipe ctor deps and inherited factories in `ɵɵngDeclareFactory`, escaped metadata strings, `@defer` dependencies, lazy NgModule lists, and declarations in any position.
- Fixed import elision to keep imports the output still uses, and the optimizer's pure wrapping of classes with static members or blocks.
- Read decorator metadata with the partial evaluator, folded number consts in template literals, and wrapped signal query predicates in `forwardRef`.
- Compiled every stacked `@HostListener`/`@HostBinding` on a member, and `animate.enter`/`animate.leave` listeners.
- Fixed parser and lexer cases: a hang on NUL, HTML void names in svg/math, non-ASCII selectors, `<` inside `@let`, escaped strings, and key spans.
- Kept the Vite dev server from serving a stale file while its component fails to compile.
- Updated Oxc to 0.157, napi-rs to 3.16, and other dependencies.

## 0.0.42 - 2026-10-20

- Linked with the application's `angularVersion`, so `img`/`video` `[src]` keeps `ɵɵsanitizeUrl` on runtimes before 22.2.2.
- Resolved template locals inside `$safeNavigationMigration` in listeners and arrow functions.
- Tied closure lifetimes to `Semantic` in validation.
- Updated Oxc to 0.155, keeping string values with lone surrogates exact or treating them as unreadable.
- Updated oxlint and other npm dependencies.

## 0.0.41 - 2026-10-14

- Matched Angular 22.2.2 emit: dropped `img|src`/`video|src` from URL sanitization and stripped the namespace on control-flow insertion-point tag names.
- Hoisted template arrow functions through `ɵɵarrowFunction`, and resolved arrow function parameters in template expressions.
- Evaluated decorator `host` and `styles` metadata statically like ngtsc, and resolved decorator metadata imported from other files.
- Reported incomplete control-flow blocks like Angular, and kept capitalised element names as elements.
- Rewrote template HMR updates to write the new template's fields instead of redefining the live definition.
- Reported missing ngtsc diagnostics for inputs, outputs, queries, and signal APIs.
- Deduped generated `i0` namespace imports against all file identifiers.
- Emitted `queries`/`viewQueries` in `ɵɵngDeclareComponent`.
- Lowered all `@angular/core` member decorators into JIT `propDecorators`, prepended synthesized signal-API decorators, and matched ngtsc's `propDecorators` member shape in `setClassMetadata`.
- Ignored `@HostBinding`/`@HostListener` on static members.
- Checked ctor param decorators (arity and unexpected) like `di.ts`, emitted `type: undefined` for `ctorParam` annotations without a runtime value, and downleveled `jit: true` on anonymous classes.
- Kept spread arguments in call/new expressions, defaults/async/rest in metadata arrow functions, and parentheses that JavaScript requires.
- Kept the comments ngtsc keeps on `ngAcceptInputType_*` declaration types.
- Updated Oxc to 0.154, napi-rs, and other dependencies.

## 0.0.40 - 2026-10-04

- Aligned the DOM sanitization schema with Angular v22: SVG, i18n, and host-binding sinks, plus promoting unknown bare elements for element bindings.
- Compiled `inputs:`, `outputs:`, and `queries:` declared in decorator metadata, and validated input transforms like ngtsc.
- Added `ngAcceptInputType_*` typing from the transform's parameter type.
- Recognized Angular decorators and signal APIs by their `@angular/core` import, matching ngtsc.
- Fixed decorator metadata dropping object methods, accessors, and computed keys.
- Fixed the linker for `ɵ` identifiers written as `\u0275` escapes, template literals in styles and host bindings, and the file's own `@angular/core` namespace in generated templates.
- Fixed incomplete `@let` declarations to report like Angular.
- Ported `specializeControlProperties` for Angular >= 21.2 (Angular 22.2 compat).
- Fixed i18n parity for attribute and ICU messages.
- Fixed template HMR component ids containing `@`.
- Updated Oxc to 0.152, napi-rs, and other dependencies.

## 0.0.39 - 2026-09-21

- Fixed JIT mode leaving dead bare imports when every specifier of an import statement is an inline `type` specifier.
- Updated Oxc, napi-rs, and related dependencies.

## 0.0.38 - 2026-08-25

- Fixed template HMR so changes reach every component that shares a template without forcing a full-page reload.
- Fixed style HMR for shared resources, multiple components in one file, imported resources, and components that remove their last style.
- Updated Oxc and related dependencies.
