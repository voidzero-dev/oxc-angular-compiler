# Changelog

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
