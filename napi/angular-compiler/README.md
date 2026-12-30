# OXC Angular Compiler

A high-performance, Rust-based Angular compiler for Node.js. Provides both a standalone transformer and a Vite plugin for Angular applications.

## Features

- **Fast compilation** - Rust-based implementation via NAPI-RS
- **Vite integration** - Full-featured Vite plugin with HMR support
- **Template compilation** - Angular template to JavaScript transformation
- **Style encapsulation** - ViewEncapsulation.Emulated support
- **Type checking** - `oxc-ngc`, which reports what `ngc --noEmit` reports, and the option
  `typeCheck` of the Vite plugin
- **Cross-file elision** - Type-only import and export detection and removal
- **Follows ngtsc** - Output and errors are compared with those of `@angular/compiler-cli`
- **Migration** - [A guide](#migrating-from-the-angular-cli) for projects of the Angular CLI, with a
  skill that lets a coding agent do it, and [one for users of 0.0.x](#upgrading-from-00x)

## Installation

```bash
npm install -D @oxc-angular/vite vite
# or
pnpm add -D @oxc-angular/vite vite
```

## Quick Start

### Vite Plugin

```typescript
// vite.config.mts

import { angular } from '@oxc-angular/vite'
import { defineConfig } from 'vite'

export default defineConfig({
  plugins: [
    angular({
      // The tsconfig that names the files of the app
      tsconfig: 'tsconfig.app.json',
      // Type errors, those of templates too, in the terminal, over the page and in builds
      typeCheck: true,
    }),
  ],
})
```

Vite starts from an `index.html` in the root of the project, which loads `/src/main.ts` and the global
styles. For a project of the Angular CLI, see [the guide](#migrating-from-the-angular-cli).

### Standalone Transformer

```typescript
import { compileTemplate, transformAngularFile } from '@oxc-angular/vite/api'

// Transform an entire Angular file
const result = await transformAngularFile(sourceCode, 'app.component.ts', {
  sourcemap: true,
})

// Compile a template only
const template = await compileTemplate('<div>{{ title }}</div>', 'AppComponent', 'app.component.ts')
```

## Upgrading from 0.0.x

0.1.0 reports mistakes that 0.0.x let through, compiles the styles of components as Vite does other CSS, and does
more for server-side rendering. Most projects are done after the five steps. If yours has
[server-side rendering](#server-side-rendering) or [is a library](#libraries-and-the-low-level-api), read that
section too.

### Steps for every project

1. Commit your work, and install the new version by its number. `^0.0.48` does not include it, and pnpm 11 and 12
   skip a version that is less than a day old unless you name it:

   ```bash
   npm install -D @oxc-angular/vite@^0.1.0
   # or
   pnpm add -D @oxc-angular/vite@^0.1.0
   ```

2. Remove `angularVersion` from `angular()` in the Vite config: the plugin takes the version that is installed.
   Many configs have `{ major: 21, minor: 0, patch: 0 }` from an old example. With Angular 22, that now stops the
   dev server and the build with "requires Angular version 22.0.0 or newer", after a warning about the option.

3. List the mistakes before you build, with the tsconfig of the app and the one of the specs:

   ```bash
   npx oxc-ngc -p tsconfig.app.json
   npx oxc-ngc -p tsconfig.spec.json
   ```

   No output means no mistakes. But with `"files": []`, as in the `tsconfig.json` of `ng new`, nothing is checked.
   - `NG4…`: Fix the tsconfig, and run the command again. These errors hide all others.
   - Other codes up to `NG6…`: Fix them, since a build can fail with them now. [The table](#errors-and-warnings) has
     the most likely ones.
   - `TS…` and `NG8…`: Type errors, which fail a build only with [`typeCheck`](#type-errors-in-the-vite-plugin). If you
     can't fix them all now, go on: a `TS…` can hide other codes, but the next step finds those too. A `TS…` with
     `unknown` in code that `ngc` accepts can be [a difference of TypeScript 7](#differences-from-ngc).

4. Build the project and run the tests. This also finds what `oxc-ngc` does not look at: errors in Sass and Less,
   and libraries that need a newer Angular.

5. Look at the built app with `npx vite preview`, or start the built server if you have one. Check the console of the
   browser, and the colours and images: [the styles of components](#styles-of-components) can change without a message.

### Errors and warnings

Mistakes in classes come up mostly in spec and story files. No option turns the errors off, except for NG2003.

| Message                                                                                     | What to do                                                                                                                                                                                                                                       |
| ------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| NG2001: `@Component is missing a template`                                                  | Add `template: ''`                                                                                                                                                                                                                               |
| NG5002 for syntax that worked, such as `n++`                                                | Your Angular does not have it yet: `++` needs 22.3, `x => y` 21.2, `...` 21.1, `+=` 20.1, `**` 20.0, and a template literal 19.2. Update Angular, or write it in another way                                                                     |
| NG6007: `declared by more than one NgModule`                                                | Declare and export the class in one NgModule, and import that in the others. In a spec, see below                                                                                                                                                |
| NG2010: `'imports' is only valid on a component that is standalone`                         | Remove `imports`: the NgModule of the component has them. Or remove `standalone: false`                                                                                                                                                          |
| NG6008: `is standalone, and cannot be declared in an NgModule`                              | Move the class from `declarations` to `imports`                                                                                                                                                                                                  |
| NG2005, NG2006, NG2007: a class has no Angular decorator                                    | Add `@Injectable()` to a service, and `@Directive()` to a base class of components                                                                                                                                                               |
| NG1010: a wrong value in a decorator (TS2345 in `oxc-ngc`)                                  | For example, write `@HostListener('click', ['$event'])`, not `'$event'`                                                                                                                                                                          |
| `Failed to preprocess style`                                                                | Fix the Sass or Less. 0.0.x printed this too, but went on and shipped the source as CSS                                                                                                                                                          |
| NG4002 to NG4005                                                                            | Fix `angularCompilerOptions` in the tsconfig. The message names the options                                                                                                                                                                      |
| NG2003: `No suitable injection token for parameter`                                         | The tsconfig has `strictInjectionParameters: true`, as `ng new` writes it, which 0.0.x ignored. Give the parameter a class as its type, or `@Inject(TOKEN)`. For services, `strictInjectionParameters: false` in `angular()` puts that off       |
| Warning: `tsconfig.json sets …, but the plugin's … option is …`                             | The option in the Vite config counts. Remove it there to use the value of the tsconfig, as `ng build` does                                                                                                                                       |
| `requires Angular version … or newer`                                                       | See step 2. If you did that, update Angular, or use an older version of the library                                                                                                                                                              |
| In the browser: `JIT compiler unavailable` or `needs to be compiled using the JIT compiler` | The app compiles templates at run time, and `platformBrowserDynamic()` no longer loads the compiler. Make `import '@angular/compiler'` the first line of `src/main.ts`, and set `define: { ngJitMode: 'true' }` if these templates use NgModules |

0.1.0 also uses the other `angularCompilerOptions` of the tsconfig, which 0.0.x ignored. Some change the output, such
as `preserveWhitespaces`, `legacyOptionalChaining` and `enableI18nLegacyMessageIdFormat`: it is then the one of `ng build`.

For NG6007 in specs, one test module takes the place of the NgModule in each test, and of `imports: [TestModule]`:

```typescript
// Before, in each `it`: @NgModule({ declarations: [Card] }) class TestModule {}
beforeEach(() => {
  TestBed.configureTestingModule({ declarations: [Card] })
})
```

### Styles of components

- **`light-dark()`:** A build now keeps it, also in global styles, where Vite rewrote it for older browsers. Browsers
  before Chrome 123, Firefox 120 and Safari 17.5 don't know it, and leave out the declaration. If you need them, set
  `css: { lightningcss: { exclude: 0 } }` in the Vite config to have it rewritten.
- **Inline `styles` and `<style>` in templates:** They now go through your PostCSS config, and through Sass or Less if
  `inlineStylesExtension` is set. If you have one of these, look at the components with such styles.
- **Relative `url()`:** The file next to the stylesheet is now found, and is part of the build. Copies in `public`
  that you made for this can go. A file that is only in `public` still works, with a warning in the build.

### Server-side rendering

- `vite` now renders the pages with `src/server.ts`, if that is the input of a server environment. Code that needs
  the browser fails there, for example with `localStorage is not defined` in the terminal. Move it into
  `afterNextRender()`, or [set the input for builds only](#srcserverts-in-the-dev-server) to render as before.
- A build now writes the pages of routes with `RenderMode.Prerender`, which the server of 0.0.x answered with a 404.
  If `/` is one of them, the fallback page for a static host is `index.csr.html`. An error in the app fails the build:
  "An error occurred while prerendering route". If a page needs something that the build can't reach, such as an API,
  set `angular({ prerender: false })`: the server then renders these routes on request.
- `index.csr.html`, the page of routes with `RenderMode.Client`, now has inline critical CSS and an inline script that
  loads its stylesheets, as rendered pages have since 0.0.48. If your Content Security Policy blocks inline scripts,
  see [the notes on CSP](#critical-css-in-ssr), or this page has no styles.
- Angular and the packages that depend on it are now linked and bundled into the server. You can remove
  `import '@angular/compiler'` from `src/server.ts`, and these packages from `ssr.noExternal`. Another package that
  Node.js should load itself goes into `ssr.external`, but no Angular package or library: they need the linker.

### Libraries and the low-level API

With `compilationMode: 'partial'`, compare the package with your last release, and try it in an app before you publish
it. Expect minified styles, `isStandalone: true`, more details in `dependencies`, and in a `vite build` the code
behind `ngDevMode`.

A build can also fail with NG3003: a template uses a class whose file imports the component's file. Move the code that
both files need to a third one. If the class injects the component, let it inject an `InjectionToken` instead, which
the component provides with `useExisting: forwardRef(() => …)`.

If you call `@oxc-angular/vite/api` yourself:

- Read `warnings` as well as `errors`. A `selector` that comes from another file, for example, is only a warning now.
- Write `encapsulation: 'Emulated'`, not `'emulated'`. Unknown values of `encapsulation`, `changeDetection` and
  `compilationMode` throw, and in TypeScript a `string` does not fit any more: declare them as `TransformOptions`.
- If you convert `start` and `end` of an error from bytes, remove that: they are indexes of the string now.
- `extractComponentMetadataSync` leaves out a `changeDetection` that is not set.
- With `jit: true`, resolve `angular:jit:style:inline;<base64>`, as you do with `angular:jit:style:file;`.

### From a version before 0.0.48, and back

- Step 3 can list more errors, such as NG5002 for `<div />` or `(click)=""` in a template, and NG2003 for a
  constructor parameter whose class is imported with `import type`.
- Before 0.0.47, `fileReplacements` did nothing for a file such as `environment.ts`. Now it works, also in the dev
  server. For builds only, set it when the `mode` of `defineConfig(({ mode }) => ({ … }))` is `'production'`.
- Since 0.0.48, the pages of a server have inline critical CSS, see [the notes on CSP](#critical-css-in-ssr).
- The [changelog](https://github.com/voidzero-dev/oxc-angular-compiler/blob/main/CHANGELOG.md) has the rest.

To go back, undo your changes from this guide, above all the removed copies of images, and install the version that you
had, for example `@oxc-angular/vite@0.0.48`. Please
[open an issue](https://github.com/voidzero-dev/oxc-angular-compiler/issues) with the message and the code it is about.

## Migrating from the Angular CLI

If your project already has `@oxc-angular/vite` 0.0.x, go to [Upgrading from 0.0.x](#upgrading-from-00x) instead.

For Angular 19 and later. The code of the app stays as it is. `ng generate` and `ng update` go on
working, so `angular.json` stays too. Until you remove `@angular/build`, `ng build` and `ng test` work
next to Vite, and you can compare. [A coding agent](#with-a-coding-agent) can do all of it for you.

### A normal project

1. Install the plugin and Vite. With SCSS files add `sass-embedded@^1`. `sass@^1` gives the same CSS, but Vite runs it
   on its main thread: ThingsBoard, with more than 500 SCSS files, builds in 25 s with it and in 14 s with `sass-embedded`.

   ```bash
   npm install -D @oxc-angular/vite vite@^8 sass-embedded@^1
   ```

   If npm stops with `ERESOLVE`, put `legacy-peer-deps=true` into `.npmrc` until you remove the CLI's builder.

2. Copy `src/index.html` to the root of the project. Vite starts there, and needs in it the `styles` of
   `angular.json` at the end of the `<head>`, and the entry point at the end of the `<body>`:

   ```html
   <!doctype html>
   <html lang="en">
     <head>
       <meta charset="utf-8" />
       <title>Shop</title>
       <base href="/" />
       <meta name="viewport" content="width=device-width, initial-scale=1" />
       <link rel="icon" type="image/x-icon" href="favicon.ico" />
       <link rel="stylesheet" href="/src/styles.scss" />
     </head>
     <body>
       <app-root></app-root>
       <script type="module" src="/src/main.ts"></script>
     </body>
   </html>
   ```

3. Write `vite.config.mts`. `test` is for Vitest, which `ng new` installs since Angular 21:

   ```typescript
   import { angular } from '@oxc-angular/vite'
   import { defineConfig } from 'vitest/config'

   export default defineConfig({
     plugins: [
       angular({
         tsconfig: 'tsconfig.app.json',
         // Type errors, those of templates too: in the terminal, over the page, and as a failed build
         typeCheck: true,
       }),
     ],
     server: { port: 4200 },
     // The folder of the CLI, so that a deployment finds the files
     build: { outDir: 'dist/shop/browser' },
     test: {
       globals: true,
       environment: 'jsdom',
       include: ['src/**/*.{spec,test}.ts'],
       setupFiles: ['src/test-setup.ts'],
     },
   })
   ```

4. Write `src/test-setup.ts`, add it to `exclude` in `tsconfig.app.json` and to `include` in
   `tsconfig.spec.json`:

   ```typescript
   import { getTestBed } from '@angular/core/testing'
   import { BrowserTestingModule, platformBrowserTesting } from '@angular/platform-browser/testing'

   getTestBed().initTestEnvironment(BrowserTestingModule, platformBrowserTesting(), {
     errorOnUnknownElements: true,
     errorOnUnknownProperties: true,
   })
   ```

   Specs for Karma can wait: `ng test` still runs them.

5. Change the scripts in `package.json`. Vitest checks no types, so `oxc-ngc` does that for the specs:

   ```json
   "start": "vite",
   "build": "vite build",
   "preview": "vite preview",
   "test": "oxc-ngc -p tsconfig.spec.json && vitest run"
   ```

Scripts and styles are now in `assets/` and have other names. If the server has cache rules for
`main-*.js`, change them.

If a build stops with `[lightningcss minify]`, the CSS has a mistake that the CLI lets through. Correct it if
you can: `css: { lightningcss: { errorRecovery: true } }` makes it a warning, but the rule can lose more than the
mistake then.

If an app that compiles nothing at run time gets much bigger, look for warnings that begin with
`Could not read what`: a component keeps all that its `imports` or its NgModule give it then.

### The options of `angular.json`

| `angular.json`                          | Vite                                                                                                                                                                |
| --------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `styles`                                | `<link rel="stylesheet" href="/src/styles.scss" />` in `index.html`                                                                                                 |
| `polyfills`                             | The first imports of `src/main.ts`, such as `import 'zone.js'`. `@angular/localize/init` also in `src/main.server.ts`                                               |
| `assets`                                | Nothing for `public`. Other folders: `vite-plugin-static-copy`                                                                                                      |
| `outputPath`                            | `build.outDir`. The CLI adds `browser` to it, Vite does not                                                                                                         |
| `fileReplacements`                      | `angular({ fileReplacements })`. In `defineConfig(({ mode }) => ({ … }))`, `mode` is `production` in a build, `development` in the dev server, and `test` in Vitest |
| `configurations`, `ng build -c staging` | `vite build --mode staging`                                                                                                                                         |
| `define`                                | `define`. The plugin sets `ngDevMode`, `ngJitMode` and `ngI18nClosureMode`, unless you do                                                                           |
| `inlineStyleLanguage`                   | `angular({ inlineStylesExtension: 'scss' })`                                                                                                                        |
| `stylePreprocessorOptions.includePaths` | `css.preprocessorOptions.scss.loadPaths`. A relative `url()` from there needs [an alias](skills/migrate-from-angular-cli/references/angular-json.md#build)          |
| `baseHref`                              | `<base href="%BASE_URL%" />` and `vite build --base=/shop/`                                                                                                         |
| `proxyConfig`                           | `server.proxy`. Vite knows no globs, and `pathRewrite` is `rewrite`                                                                                                 |
| `server`, `ssr`, `outputMode`           | A server environment and `angular({ outputMode })`, see [the config](skills/migrate-from-angular-cli/references/ssr.md#config)                                      |
| `localize`                              | [A small plugin in the project](skills/migrate-from-angular-cli/references/i18n.md), with one build per locale or one for all                                       |
| `serviceWorker`                         | [A script after the build](skills/migrate-from-angular-cli/references/service-worker.md)                                                                            |
| Several projects, libraries             | [One Vite config per app](skills/migrate-from-angular-cli/references/workspaces.md). ng-packagr can stay                                                            |

[All options](skills/migrate-from-angular-cli/references/angular-json.md), and
[tests with zone.js, Karma or Jasmine](skills/migrate-from-angular-cli/references/tests.md).

### What has no equivalent

- `security.autoCsp`, budgets other than `initial`, and inlined Google Fonts.
- `ng e2e`, `ng deploy` and other targets that start the build of `angular.json`: they still use the CLI.
- Builders of others, such as `@angular-builders/custom-webpack`, and Native or Module Federation: what they
  do has to be done again in Vite. Nx was only tried in its folder layout.

### With a coding agent

The package has a skill for this, in the [Agent Skills](https://agentskills.io) format. It tells an agent how to
take stock of a project, migrate it step by step, and prove that the result does the same. Install the plugin,
and tell your agent:

> Migrate this project from the Angular CLI to Vite. Follow
> `node_modules/@oxc-angular/vite/skills/migrate-from-angular-cli/SKILL.md`.

Or put the skill where agents look for skills, from the installed package or from this repository:

```bash
npx skills sync
npx skills add voidzero-dev/oxc-angular-compiler
```

pnpm 12 finds the skill when it installs the package, and `pnpm approve` puts it there.

## API Reference

### Package Exports

| Export                         | Description                                                                                |
| ------------------------------ | ------------------------------------------------------------------------------------------ |
| `@oxc-angular/vite`            | Vite plugin                                                                                |
| `@oxc-angular/vite/api`        | Low level API                                                                              |
| `@oxc-angular/vite/dts`        | `augmentDeclarations`, for `.d.ts` from a `tsc` run ([more](#declarations-from-a-tsc-run)) |
| `@oxc-angular/vite/type-check` | `TypeCheckProcess`, which type checks a project ([more](#type-checking))                   |

### Core Functions

#### Template Compilation

```typescript
// Asynchronous
compileTemplate(
  template: string,
  componentName: string,
  filePath: string,
  options?: TransformOptions
): Promise<TemplateCompileResult>
```

#### Full File Transformation

```typescript
transformAngularFile(
  source: string,
  filename: string,
  options?: TransformOptions,
  resolvedResources?: ResolvedResources,
  moduleCache?: ModuleCache
): Promise<TransformResult>
```

With `resolveImportedValues`, a `ModuleCache` keeps what the compiler finds out
about the imports of a file for the next ones, and for `compileComponentHmrUpdate`.
It does not look at the disk again: call its `evict(path)` when the content of a
script changes, and its `clear()` when a file is created or deleted, or for a
`package.json`.

It follows the `import` and `export` declarations of ES modules, `export =` and
`import x = require('./y')`. See [Errors](#errors) for what it can't tell.

#### Errors

Compile errors are in the `errors` of a result (`OxcError[]`), not thrown. The
`start` and `end` (exclusive) of a label are indexes into the source string
(UTF-16 units).

An error that Angular's compiler has a code for carries it: `code.name` is
`NG2008` for a template or stylesheet that is not found. It is `null` for others,
like syntax errors.

A value of a wrong type, and one that can't be determined statically, are errors
(NG1010) when they are for Angular's compiler, whatever the other files of the program
are. A field that needs one value, like `selector` or `inputs`, gets a warning when this
can't be told, and the class is compiled as if the field was not there. Without its
`template` or `templateUrl`, a component is not compiled:

- the module that the value is imported from is not found, or can't be read. With a
  `tsconfigPath`, an import of a relative path that has no file is an error;
- the value is a function in an object or list of another module;
- the file neither declares nor imports a name that the value is computed from, like
  `DEBUG` in `DEBUG ? 'a' : 'b'`: another script of the program can;
- the value is too large, or a text that is no valid Unicode (`'\uD800'`).

Without `resolveImportedValues`, this can't be told of any import. The warning names the
option then. In `styles`, and in what describes inputs, outputs, queries, host bindings and
host listeners, it is an error.

A constant or function that needs its own value, like `const LIST = [A, ...LIST]`, ends
Angular's compiler with a `RangeError`. Here the decorator that reads it has that error
(`RangeError: Maximum call stack size exceeded`). `extractComponentUrls` has no place for
it and gives no URL. A function that calls itself more than about 150 levels deep has the
error too: Angular's compiler gets to more than 1,000.

In JIT mode the JavaScript engine evaluates the decorators, and not Angular's compiler.
There is a warning when a value of the same file fails then because it needs itself, with
the `ReferenceError` or `RangeError` of the engine.

Each file is compiled on its own. These errors of Angular's compiler are missing when
what a decorator lists comes from another file. `oxc-ngc` and the option `typeCheck` report
them, as they read the whole program ([Type Checking](#type-checking)):

- NG1010 for `schemas`, and in most cases for what is no class in a list of classes;
- NG2005 (a class in `providers` has parameters, but no decorator of Angular) when the class
  has one whose metadata has an error, like `@Directive({ selector: unknown })`. The file of
  the class has that error;
- NG2011 (a class in the `imports` of a component or an NgModule is not standalone) and
  NG2012 (it is none that a component can import, or has `jit: true`). The first one tells
  which NgModule declares the class, and any file of the program can be that one. The second
  one needs the file of each class that a component imports, which would make a build a good
  deal slower;
- NG3003 (an import would close a cycle) for a component of a library whose NgModule is in
  [another file](#library-builds-dts);
- NG3004 (the template uses a class that its package does not export), unless
  `compilationMode` is `partial`. There it is a warning if the types of the package also have
  a line such as `export import Size = shapes.Size`;
- NG6002 and NG6003 for an NgModule that imports or exports itself through other files;
- NG6004 (an NgModule exports a component, directive or pipe that it neither declares nor
  imports);
- NG6007 (more than one NgModule declares the class);
- the `RangeError` above for a list in `schemas` or `animations`, and for one inside of
  the list that a component `imports` (`imports: [LIST]`, but not `imports: LIST`).

#### Component Metadata Extraction

```typescript
// Extract templateUrl and styleUrls. Pass the options the file is transformed
// with (`resolveImportedValues`, `baseDir`, `tsconfigPath`) so the URLs are
// evaluated the same way, imported constants included. `withStyles` also gives
// the inline styles, to process before the first transform of the file.
extractComponentUrls(
  source: string,
  filename: string,
  options?: TransformOptions,
  moduleCache?: ModuleCache,
  withStyles?: boolean
): Promise<ComponentUrls>
```

#### Style Processing

```typescript
// Apply ViewEncapsulation.Emulated
encapsulateStyle(
  css: string,
  componentId: string,
  angularVersion?: AngularVersion // default: the latest
): string
```

#### HMR Support

```typescript
// Generate HMR update module
generateHmrModule(
  componentId: string,
  templateJs: string,
  styles?: string[],
  declarationsJs?: string,
  constsJs?: string,
  angularVersion?: AngularVersion // default: the latest
): string
```

##### HMR + reload behavior matrix

The Vite plugin's `handleHotUpdate` hook dispatches every file change
into one of these branches. It decides like Angular CLI's dev server
(`@angular/build`), with the differences below:

| File                                                                 | Change                                                                                  | Action                                    |
| -------------------------------------------------------------------- | --------------------------------------------------------------------------------------- | ----------------------------------------- |
| External `.html` (templateUrl)                                       | any                                                                                     | `angular:component-update` HMR, no reload |
| External `.css/.scss/.sass/.less` (styleUrl)                         | any                                                                                     | `angular:component-update` HMR, no reload |
| Component `.ts`                                                      | `template`, `templateUrl`, `styles`, `styleUrl` or `styleUrls` edited, added or removed | `angular:component-update` HMR, no reload |
| Component `.ts`                                                      | class body, imports, other decorator metadata                                           | full reload                               |
| Non-component `.ts` (utils, services, constants, lazy `*.routes.ts`) | any                                                                                     | full reload                               |
| Other file a component imports (`.json`, `.js`, `?raw`, a library)   | any                                                                                     | full reload                               |
| Global stylesheet (no `styleUrl` owner)                              | any                                                                                     | Vite default style HMR                    |
| Anything in `node_modules/` or `*.spec.ts`                           | any                                                                                     | ignore                                    |

An update creates the views of its component again, so what is in them loses its
state. Only the components that an edit changes something of are updated: none if
a file is saved as it was, one if only its template is edited in a file with
several components, and all that have a shared template or stylesheet. A file that
the inline styles of a component import (a Sass partial) can update all
components of the component's file.

Angular CLI reloads the page for a change of `styleUrls`, and for one of a
component whose decorator has a spread or a method, or that has a second
decorator.

A template, stylesheet or script of the page that is created or deleted counts
as an edit of it. Module runners of server environments (SSR) take no component
updates: they load the app again for each of these changes, but only a few times
for very many at once (another branch). After a change, `vite.ssrLoadModule`
evaluates the changed modules, the ones that import them and all components
again.

An update with an error (in the template, a stylesheet or a file they need)
changes nothing on the page: it keeps the component as it is and shows Vite's
error overlay, until an update succeeds. A page that is loaded with an error is
reloaded when the error is fixed.

Set `liveReload: false` to disable both HMR and reloads: the plugin sends no
event, and an edit that Vite would reload the page for is not reported to it.
The next page load gets the new code. Vite still updates what accepts its
updates, such as a global stylesheet.

"No reload" means no reload is requested. Vite full-reloads any changed
`.html` whose module list is empty or holds no `js` module, so the plugin
registers each component template in the module graph (`addWatchFile`) and
returns it as its own HMR boundary. Without that, Vite puts a `full-reload`
on the socket on top of every template edit. Its client usually drops that
payload because the path does not match `location.pathname` — but in
`middlewareMode` the path is `*`, which always reloads
([#443](https://github.com/voidzero-dev/oxc-angular-compiler/issues/443)).

`index.html` is not a component template, so it still triggers a full reload.

The code for these updates is in the form of the installed Angular version. A
component that this version can't update gets none, and each edit of it reloads
the page: all components with 19.0.0, and before 19.1.2 those with a shadow root
(`ViewEncapsulation.ShadowDom`). The same goes for all components of a library
that the dev server compiles in `'partial'` mode.

### Transform Options

```typescript
interface TransformOptions {
  // Version of the Angular runtime that the output is for (default: the latest).
  // For a prerelease, also set `prerelease` ('next.0')
  angularVersion?: AngularVersion

  // Output
  sourcemap?: boolean

  // Compilation mode
  jit?: boolean
  hmr?: boolean
  // With `hmr`, compile each template again for the values of `templateUpdates` (default: true)
  hmrTemplateCode?: boolean
  advancedOptimizations?: boolean
  // 'partial' is for a library: ɵɵngDeclareComponent, ... (default: 'full')
  compilationMode?: 'full' | 'partial'
  // ɵsetClassMetadata() for TestBed, guarded by `ngDevMode` (default: true)
  emitClassMetadata?: boolean
  // Have the runtime read the classes in ɵsetClassMetadata() and ɵɵsetNgModuleScope() when it needs
  // them, for files that import each other and run as modules of their own, as in a dev server
  // (default: false, as ngc writes them)
  lazyClassReferences?: boolean

  // i18n (note the capital N, as the N-API bindings generate it)
  i18NUseExternalIds?: boolean
  enableI18nLegacyMessageIdFormat?: boolean
  i18nPreserveWhitespaceForLegacyExtraction?: boolean // default: true
  i18nNormalizeLineEndingsInICUs?: boolean

  // Final component style output
  minifyComponentStyles?: boolean
  // Browsers the minified styles have to work in, as Lightning CSS targets
  componentStyleTargets?: StyleTargets
  // Features of Lightning CSS to lower always, or never (1048576: `light-dark()`)
  componentStyleInclude?: number
  componentStyleExclude?: number

  // Default for components that do not set their own (project-wide option)
  preserveWhitespaces?: boolean

  // Component metadata. transformAngularFile reads it from the decorator and
  // ignores these. compileTemplate only takes `host`, and compileForHmr only
  // `encapsulation` (default: 'Emulated')
  host?: HostMetadataInput
  encapsulation?: 'Emulated' | 'None' | 'ShadowDom' | 'ExperimentalIsolatedShadowDom'
  // Have no effect
  selector?: string
  standalone?: boolean
  changeDetection?: 'OnPush' | 'Eager' | 'Default'

  // Angular compiler options of the same name (default: false / unset)
  forbidOrphanComponents?: boolean
  enableTemplateSourceLocations?: boolean // needs rootDirs; full mode only
  // NG2003 for an @Injectable whose constructor has a parameter with no DI token,
  // NG2016 for an @Injectable/@Component/@Directive inheriting such a constructor
  // from a base class in the same file, or in another file with
  // resolveImportedValues (not from a .d.ts or node_modules)
  strictInjectionParameters?: boolean
  // NG2023 for a component, directive or pipe with `standalone: false`
  strictStandalone?: boolean
  // Whether NG8012 and NG8013 (a class of `deferredImports` used outside of
  // `@defer`) look into `<ng-template>` and control flow blocks, as in ngtsc.
  // Nothing else of a template is type-checked
  strictTemplates?: boolean // default: true since Angular 22
  fullTemplateTypeCheck?: boolean // before Angular 22
  // In full mode, read the typings of packages for the types in dtsDeclarations
  declaration?: boolean
  // `@defer` loads only the classes of `deferredImports` lazily, none of `imports`
  onlyExplicitDeferDependencyImports?: boolean
  // Name the files of styleUrls and stylesheet `<link>`s in ɵɵExternalStylesFeature
  // instead of inlining them, for a dev server that serves component styles
  externalRuntimeStyles?: boolean
  // false leaves a class the file doesn't export as written, unless it is
  // standalone (default: true)
  compileNonExportedClasses?: boolean
  // `a?.b` in a template gives null for a missing `a`, not undefined
  // (default: true before Angular 22 and without an angularVersion, else false)
  legacyOptionalChaining?: boolean
  // TypeScript's option, for the classes of JIT mode and those with `jit: true`:
  // import __decorate, __param and __metadata from tslib, not declare them in each file
  // (default: the tsconfig's value where other files are read, else false)
  importHelpers?: boolean
  // TypeScript's option, for JIT mode, whose output is JavaScript: false runs the
  // field initializers after the parameter properties are assigned (default: the
  // tsconfig's value where other files are read, else true). For AOT output, false
  // adds the constructor that tsc gives a derived class with fields. With
  // `emitDecoratorMetadata`, a component, directive, pipe or NgModule that another
  // package's decorator is on, too, then gets an empty `design:paramtypes`, which
  // tsc does not write
  useDefineForClassFields?: boolean
  // TypeScript's `experimentalDecorators`. When `false`, JIT mode and classes with `jit: true` keep
  // the decorators of other packages, for TypeScript to lower (default: the tsconfig's, else true)
  experimentalDecorators?: boolean
  // Roots that ɵsetClassDebugInfo's filePath, source locations and the component
  // IDs of HMR (`path@Class`, the keys of `templateUpdates`) are relative to
  rootDirs?: string[]
  // ts.sys.useCaseSensitiveFileNames; false lowercases those paths, like ngtsc
  // (default: true)
  useCaseSensitiveFileNames?: boolean

  // Cross-file elision
  crossFileElision?: boolean
  // Evaluate decorator metadata imported from other files (as ngtsc does), also
  // the constants and enums of a package's .d.ts files
  resolveImportedValues?: boolean
  // List the directives and pipes that a template uses in its component, as ngc does, so that a
  // bundler can drop the others. For full compilation without `hmr`, with `resolveImportedValues`
  // (default: false, where the runtime finds them)
  staticDependencies?: boolean
  baseDir?: string
  // Used where other files are read: `paths`, `baseUrl`, `customConditions`,
  // `lib`, and `emitDecoratorMetadata` for the classes of JIT mode and the
  // constructors that `useDefineForClassFields: false` adds
  tsconfigPath?: string
  // The absolute path of a file that is read -> of the one to read instead
  fileReplacements?: Record<string, string>
  // The name of an import, such as a host directive -> the path of the module that
  // declares it, to import it from there and not from a barrel
  resolvedImports?: Map<string, string>
}
```

### Vite Plugin Options

```typescript
interface PluginOptions {
  // Project configuration
  // The app's tsconfig (relative to the working directory), also used by
  // Vite to strip TypeScript (its `tsconfig` option, Vite 8.3+), so
  // `useDefineForClassFields: false` applies. Its angularCompilerOptions (also
  // from the configs it extends) are used as by ngc and `ng build`, unless an
  // option of the same name below is set: that wins, with a warning when the two
  // differ. `compilationMode` is not read from there. The checks of templates,
  // such as extendedDiagnostics, are for `typeCheck`.
  // What ngtsc reports for them (NG4002 to NG4005) fails the build.
  // The compiler reads values from other files (decorator metadata, const
  // enum members, base classes) through its `paths`, `baseUrl` and
  // `customConditions`, from the referenced project that includes the file
  // when it only lists `references` (as ng new's tsconfig.json). This option
  // also turns on Vite's `resolve.tsconfigPaths`, unless the config sets it, so
  // that the imports of the app are resolved through them in dev and in Vitest,
  // too (before Vite 8.3, through the nearest tsconfig.json). It does not if an
  // entry of `paths` ends in `.d.ts`, since Vite would load that file as the
  // module: leave out the extension, and TypeScript still finds the types.
  // Without this option: Vite's `tsconfig`, else tsconfig.json in Vite's root
  // when it exists (Vite's own options are then left as they are)
  // The dev server restarts when a value that the output depends on changes in
  // that tsconfig, a config it extends or one it references: `paths`,
  // `customConditions`, `target`, `strict`, `angularCompilerOptions`, ...
  // `vite build --watch` builds again with the new `paths`, but Vite's
  // TypeScript transform keeps options such as `verbatimModuleSyntax` or
  // `useDefineForClassFields` until you start the build again (with a warning)
  tsconfig?: string
  // Report type errors, those of templates too, in the terminal and over the page, and
  // fail a build for one (default: false), see "Type errors in the Vite plugin"
  typeCheck?: boolean
  // Default: the working directory, or the `cwd` of a build without Vite
  workspaceRoot?: string
  // Application's Angular version, used for app code and linked libraries
  // (default: the installed @angular/core version, else latest). Not needed for
  // an app: the plugin warns when another version is installed
  angularVersion?: AngularVersion // { major, minor, patch, prerelease? }

  // 'partial' for a library build (default: 'full'), see "Library builds"
  compilationMode?: 'full' | 'partial'

  // Features
  // JIT: components compiled at run time. Each app module first imports
  // @angular/compiler (resolved from Vite's root; install it in the app),
  // like the Angular CLI's polyfills for aot: false. Not in partial mode.
  // Without it, `platformBrowserDynamic()` becomes `platformBrowser()`, as in
  // the CLI, so that the app does not load the compiler.
  jit?: boolean
  liveReload?: boolean
  // Default: zoneless unless zone.js is installed (see below)
  zoneless?: boolean
  // Source maps of application code (`scripts`, default: true), and with `vendor`,
  // also of the packages that the linker and the build optimizer change
  sourceMap?: boolean | { scripts?: boolean; vendor?: boolean }
  // ɵsetClassMetadata() for TestBed; a production build leaves it out (default: true)
  emitClassMetadata?: boolean

  // Style processing
  // The language of inline `styles` and of `<style>` in inline templates
  // (default: 'css'), like the Angular CLI's inlineStyleLanguage
  inlineStylesExtension?: string
  minifyComponentStyles?: boolean | 'auto'

  // File replacements, relative to `workspaceRoot`, applied to every module
  // that resolves to `replace`. Not applied in builds that emit declarations
  // (tsdown `dts`, rolldown-plugin-dts, vite-plugin-dts)
  fileReplacements?: Array<{
    replace: string
    with: string
  }>

  // SSR
  ssrEntry?: string
  // Give @angular/ssr the client CSS in the SSR manifest, so it inlines the
  // critical CSS of each server-rendered page (default: true, like the
  // Angular CLI's production builds; see below). In an app without a server,
  // true inlines it into its pages, with the package beasties (default: not)
  inlineCriticalCss?: boolean
  // What a build prerenders, like the Angular CLI's `outputMode`: see
  // "Prerendering" below (default: the `RenderMode.Prerender` routes)
  outputMode?: 'server' | 'static'
  // false: render `RenderMode.Prerender` routes on request (default: true)
  prerender?: boolean

  // Template hook, applied during both the initial build and HMR, and by `typeCheck`
  templateTransform?: (content: string, filePath: string) => string

  // The options from here to `legacyOptionalChaining` are Angular compiler
  // options of the same name. The default of each is its value in the tsconfig
  // that `tsconfig` tells of, else the one named here.

  // For components without a `preserveWhitespaces` of their own (default: false)
  preserveWhitespaces?: boolean

  // How the message IDs of translations are computed, see "i18n" below
  enableI18nLegacyMessageIdFormat?: boolean // default: false
  i18nPreserveWhitespaceForLegacyExtraction?: boolean // default: true
  i18nNormalizeLineEndingsInICUs?: boolean // default: false

  // Default of these: false
  forbidOrphanComponents?: boolean
  // ngtsc reads it from the tsconfig since Angular 22.1
  enableTemplateSourceLocations?: boolean
  // NG2023 for a component, directive or pipe with `standalone: false`
  strictStandalone?: boolean
  // `@defer` loads only the classes of `deferredImports` lazily, none of `imports`
  onlyExplicitDeferDependencyImports?: boolean
  // false leaves a class its file doesn't export as written, unless it is
  // standalone (default: true)
  compileNonExportedClasses?: boolean
  // NG2003 for an @Injectable whose constructor has a parameter with no DI
  // token, NG2016 for an @Injectable/@Component/@Directive inheriting one
  // from a base class in this or another file (not from a .d.ts or node_modules)
  strictInjectionParameters?: boolean
  // `a?.b` in a template gives null for a missing `a`, not undefined
  // (default: true before Angular 22, where ngtsc does not read it from the
  // tsconfig, false since)
  legacyOptionalChaining?: boolean

  // Roots for ɵsetClassDebugInfo's filePath and source locations,
  // resolved against workspaceRoot (default: [workspaceRoot], like ngtsc)
  rootDirs?: string[]
  // false lowercases those paths, like ngtsc on macOS and Windows
  // (default: checked on the project's file system, like ts.sys)
  caseSensitiveFileNames?: boolean

  // Packages the linker leaves partial (`ɵɵngDeclare*`), in dev and builds,
  // matched by node_modules path or nearest package.json name: they need the
  // JIT compiler (@angular/compiler at runtime). A fully compiled one loses what
  // its NgModules export, see "Components" (default: none). With an entry,
  // `platformBrowserDynamic()`, which loads that compiler, stays as it is.
  // Packages in Vite's optimizeDeps.exclude are linked. If one imports a library
  // that is in the app only through others, add that to optimizeDeps.include, or
  // dev loads it twice (the plugin does so for @angular/common).
  linkerExclude?: string[]
}
```

Component styles go through Sass, Less and the PostCSS config, but not through other Vite plugins. So with Tailwind CSS, a stylesheet of a component that has `@apply` needs `@tailwindcss/postcss` in the PostCSS config: `@tailwindcss/vite` does not see it, and the plugin warns that the `@apply` is left.

`minifyComponentStyles` resolves like this:

- `true`: always minify component styles
- `false`: never minify component styles
- `"auto"` or `undefined`: follow the resolved Vite minification settings (without Vite, see [Rolldown and tsdown](#rolldown-and-tsdown-without-vite))

For `"auto"`, the plugin uses `build.cssMinify` when it is set, otherwise it falls back to `build.minify`. In dev, `"auto"` defaults to `false`.

Minified component styles only use syntax the browsers of `build.cssTarget` support, like the CSS that Vite minifies. Only `light-dark()` stays as it is, also in global styles, as in the Angular CLI: what Lightning CSS writes instead ignores a dark mode that the app switches on, and can lose both colours. To choose yourself what is rewritten, set `css.lightningcss.include` or `exclude`, which also apply to component styles. With `exclude: 0`, `light-dark()` is rewritten too.

Files that component styles refer to with a relative `url()` are emitted or inlined like Vite's other assets. The URL is relative to the file that contains it, which can be one that the stylesheet imports. In `compilationMode: 'partial'` they are always inlined, as ng-packagr does, and so is a file with a `#` or `?` in its path, which Vite cannot import. A URL like `/logo.png` leads to the file in `public`, also when Vite has a `base`.

### Decorators without `experimentalDecorators`

In a project whose tsconfig does not set `experimentalDecorators`, the decorators of other packages
are those of JavaScript, which TypeScript transforms, as no browser supports them. ngtsc leaves them
to TypeScript, and so does the plugin: a file that still has a decorator after the compiler, or that
the compiler has nothing to do with, goes through the TypeScript of the project (`transpileModule`,
target ES2022). `typescript` must be installed for that. It is loaded for the first such file, and not
at all in a project without one. A decorator of a parameter is an error, as in TypeScript.

Whether a file has `experimentalDecorators` is up to whatever strips its types: Vite and Rolldown
read the nearest tsconfig, or the one of their `tsconfig` option, and `oxc.decorator.legacy`.

### Server environments (SSR)

Like the Angular CLI, the plugin defines `ngServerMode` as `true` in server
environments, in dev and in builds. It adds `@angular/core` and the installed
packages that depend on it to their `resolve.noExternal`: loaded by Node.js, they
would lack the linker, `ngServerMode` and the other defines. Other dependencies
stay external, unless you set `ssr.noExternal`. An entry of `ssr.external` wins,
so do not list Angular packages or libraries there: the server would fail with
"needs to be compiled using the JIT compiler". The plugin warns about them.
In Vitest, the plugin sets neither: use `test.server.deps.inline` there.

The file with the `AngularAppEngine`, `AngularNodeAppEngine` or `CommonEngine` of
`@angular/ssr` first loads what the CLI's `polyfills.server.mjs` has: `zone.js/node`
(`zone.js` when Rolldown's `platform` is not `node`), unless the app is
[zoneless](#zonejs-and-asyncawait), and `@angular/platform-server/init`, which defines
the DOM types, such as `HTMLElement`. An app with `$localize` imports
`@angular/localize/init` itself, in `src/server.ts` as in `src/main.ts`.

The server renders into the page of the client, also in dev: the HTML file in the client's
`build.rolldownOptions.input`, such as `src/index.html`, or else `index.html` in Vite's root.
If there are more, it is the only one with the name `index.html`. If the page is in a folder
of the root, such as `src/index.html`, and the app is not served at `/`, set an absolute
`base` such as `/shop/`, not `./`.

### `src/server.ts` in the dev server

Like `ng serve`, `vite` renders the pages of the app with its server: the
`reqHandler` that `src/server.ts` exports (see `createNodeRequestHandler` and
`createRequestHandler` of `@angular/ssr`) answers each request that Vite does not
answer itself, API routes included, also outside Vite's `base`: only `/` is
redirected to it. The pages have Vite's client and hot updates, and an edit of
the server, the app or `index.html` is in the next page.
Routes with `RenderMode.Prerender` are rendered on request.

```typescript
// vite.config.ts
export default defineConfig({
  plugins: [angular()],
  environments: {
    ssr: { build: { rolldownOptions: { input: { server: 'src/server.ts' } } } },
  },
})
```

- The server entry is the `rolldownOptions.input` (or `build.ssr`) of a server
  environment. An entry that does not name `reqHandler` is not loaded, and the
  client renders the pages. To keep it so with a `reqHandler`, set the input for
  builds only (`command === 'build'` in the config).
- `@angular/ssr` answers the hosts of `server.allowedHosts` and of the dev server.
- `OPTIONS` requests reach the server too, unless the config sets `server.cors`.
- A server in middleware mode, or a plugin that answers the page requests itself,
  works as without this. It can load `src/server.ts` too, for example with
  `server.ssrLoadModule('/src/server.ts')`, and call its `reqHandler`.
- Not in Vitest: a test of `src/server.ts` has to set the manifests itself.

### Prerendering

Like `ng build` with an `outputMode`, a build of the server prerenders the
routes that the app's server routes give `RenderMode.Prerender`. It loads the
built server in a worker thread, calls each `getPrerenderParams`, renders the
routes and writes each page to `<route>/index.html` in the output directory of
the client. The server serves these pages too, and has the routes of the app, so
it does not look for them on its first request.

- `outputMode: 'server'` does this for any app with `AngularAppEngine` or
  `AngularNodeAppEngine`. Without the option, only an app that uses
  `RenderMode.Prerender` in its own code is prerendered.
- `outputMode: 'static'` is for a site without a server: redirects get a page,
  and a route with `RenderMode.Server` fails the build. The server is still
  built, since it renders the pages; do not deploy it.
- The client's own page is also written as `index.csr.html`, the CLI's name for
  it, since the page of `/` takes the place of `index.html`. With
  `outputMode: 'server'` there is no `index.html` if `/` is not prerendered, as a
  static host in front of the server would serve it. A static site needs
  `index.csr.html` for its client-rendered routes, as the fallback page of the
  host. With `withAppShell()` a server gives the app shell for those routes, and
  it is the `index.html` of a static site that does not prerender `/`.
- As with the CLI, an error in a route fails the build (one of the router only
  since Angular 22.2; before, the page is left out, with a warning). The build
  then removes the files that it wrote, also those of the client. To look at the
  server, build it with `prerender: false` and without `outputMode`.
- Also as with the CLI, `PrerenderFallback` says what the server does with other
  parameters of a route, and other URLs that only a `**` prerender route matches
  are a 404. The app can `fetch` its API routes when `src/server.ts` exports
  `reqHandler`, and the files of the client build.
- The client must be built first: `vite build --app` with `client` before the
  server in `environments`, or `vite build` and then `vite build --ssr` with the
  same `environments.client.build.outDir`.
- The pages render in worker threads: one for every 20 routes, up to one less
  than the number of cores. `NG_BUILD_MAX_WORKERS` sets another limit.

The server renders these routes on request, and other URLs of a `**` route with
them, when nothing was prerendered: with `prerender: false`, in watch mode, and,
with a warning, when Node.js cannot load the server (for example one for an edge
runtime) or there is no client build. With `outputMode` set, the last two fail
the build instead.

Unlike the CLI, the plugin does not build a server per locale, and it writes no
`prerendered-routes.json`.

### Event replay and incremental hydration

Like the Angular CLI, the plugin puts the event dispatch contract of the
installed `@angular/core` at the start of the `<body>` of the page the server
renders. This small inline script records events until the app hydrates:
`withEventReplay()`, `@defer (hydrate on interaction)` and
`@defer (hydrate on hover)` do not work without it. `@angular/ssr` removes it
from the page when the app uses neither. It gets the page's `ngCspNonce` as
`nonce`. `index.csr.html`, which has nothing to hydrate, does not have it, and
neither has a page whose `index.html` has no `<body>` tag.

### Module preloads of lazy routes

Like the Angular CLI, a page of the server or a prerendered one has a
`<link rel="modulepreload">` for the file of each lazy route it shows and the files
that this one imports, since Angular 19.1 and up to ten. `loadComponent` and
`loadChildren` have to return `import('…')` or `import('…').then(…)` for that. The
server gets the names of the files from the client build of the same run, such as
`vite build --app`: after a `vite build --ssr` alone, the pages have no such links.

### Content Security Policy

With `ngCspNonce` on an element of `index.html` (usually the app root), the page
gets its value as the `nonce` of each `<script>` and `<style>`, and of links to
stylesheets and module preloads, like in the Angular CLI: also of the tags that
Vite adds, and in dev. A tag that has a `nonce` keeps it. With Vite's
`html.cspNonce`, Vite does that with its own value.

### Critical CSS in SSR

Like the Angular CLI, the SSR manifest gives `@angular/ssr` the CSS files of
the client build, so each server-rendered page gets the CSS it uses in a
`<style>`, and loads the stylesheets without blocking rendering. The manifest
follows the `@angular/ssr` installed for the server file that creates the
`AngularAppEngine` / `AngularNodeAppEngine` (e.g. `src/server.ts`):

| `@angular/ssr`              | The manifest has                                                                                                 |
| --------------------------- | ---------------------------------------------------------------------------------------------------------------- |
| 22.2+ (depends on beasties) | `criticalCssPlans`, compiled with the beasties `@angular/ssr` depends on, and the page's `ngCspNonce` as `nonce` |
| 19 to 22.1                  | the CSS files as server assets, by file name, with relative `url()`s made relative to the page                   |

- With `vite build --app`, all CSS files of the client build are given, as the
  CLI gives them. A server built in a separate run reads the CSS files that the
  built client `index.html` links.
- Before 22.2, `@angular/ssr` finds a stylesheet by its file name only, so two
  CSS files of the same name (in different directories) warn.
- `@angular/ssr` inlines a stylesheet without the `media` of its link, so the
  CSS of a file that the page links only with `media` (e.g. `media="print"`)
  is given inside `@media <that media>`. Some `media` values `@angular/ssr`
  would turn into `media="all"` when it defers the link (22.2+: any character
  but letters, digits, `_`, spaces and `-(),:.`, e.g. `(width >= 600px)`; before
  22.2: also features other than `width`, `height`, `aspect-ratio`, `color`,
  `resolution`..., e.g. `(prefers-color-scheme: dark)`). Such a file gets no
  critical CSS and the build warns; 22.2+ then logs "Unable to locate
  stylesheet" for its link on each render.
- As with the CLI, the critical CSS is an inline `<style>`, and the
  stylesheets load with an inline script (22.2+) or inline `onload` handlers
  (before 22.2, without a nonce). Under a Content Security Policy that blocks
  inline scripts and styles, put `ngCspNonce` on the app root (22.2+: the
  plugin passes the nonce of the built `index.html` as `nonce`; before 22.2,
  `@angular/ssr` reads it from each rendered page), and both get it. Or set
  `inlineCriticalCss: false`. Otherwise the CSP blocks them, and the
  stylesheets stay `media="print"`: the page renders unstyled.
- `index.csr.html` (served as is for `RenderMode.Client`) gets its critical CSS,
  which is that of the page before the app renders, when the server is built. It
  has an inline script for its stylesheets, with the `ngCspNonce` of the page. A
  stylesheet that does not block the page stays as it is: one that is `disabled`,
  or has `media="print"` or an `onload`.
- When the build cannot find `@angular/ssr` from that file, it lists the
  CSS files as for 19 to 22.1, and `index.csr.html` gets no critical CSS; when it
  cannot load the beasties of a 22.2+, no page gets any. Both warn.
- `inlineCriticalCss: false` turns it off.

### Critical CSS in an app without a server

The production builds of the Angular CLI also inline the critical CSS of an
`index.html` that the browser renders: the CSS for what is in the file itself,
such as a loading screen. For the same with Vite, install `beasties`, which the CLI
uses, and set the option:

```bash
npm install --save-dev beasties
```

```ts
angular({ inlineCriticalCss: true })
```

`vite build` then does it for each HTML page. The page has an inline `<style>` and
an inline script for its stylesheets: under a Content Security Policy that blocks
them, it needs `ngCspNonce`, as above, or `html.cspNonce` of Vite. An app has a
server if it has an environment for one, or the file `src/main.server.ts`
(`ssrEntry`).

### zone.js and `async`/`await`

zone.js cannot track native `await`. Unless the app is zoneless, the plugin
downlevels `async` functions, async generators and `for await` to generators in
application code and in its dependencies (prebundled ones too), as the Angular
CLI does for apps with `zone.js` in their polyfills, so `fakeAsync` with
`tick()`/`flushMicrotasks()` drives code that awaits, and change detection runs
after an `await`. The helpers are imported from `@oxc-project/runtime`, which
Vite resolves. A dependency file that cannot be parsed is left as it is, with a
warning. The same on the server, where a page waits for what the app does after
an `await`; packages that Node.js loads itself (external ones) stay as they are.

Without `zoneless`, an app is taken to be zoneless when no `node_modules` above
the Vite root contains `zone.js`. Set `zoneless: true` to keep `async` native in a
zoneless app that still has zone.js installed (`npm uninstall zone.js` leaves it in
`node_modules`, as an optional peer dependency of Angular), or `zoneless: false` to
force the downleveling.

### Library builds (`.d.ts`)

For publishing an Angular library (the ng-packagr-style workflow, e.g. with
Rolldown/tsdown), set `compilationMode: 'partial'`. This emits partial
declarations (`ɵɵngDeclareComponent`, …) in the JavaScript output, and the
plugin also augments the emitted `.d.ts` with Angular's Ivy type declarations
(`static ɵfac`, `static ɵcmp`, …) so downstream consumers get full template
type-checking against your library.

Such a build leaves to the app what only the app
knows, as ng-packagr does: `ngDevMode`, `ngJitMode`, `ngServerMode` and
`ngI18nClosureMode` stay in the code, the build optimizer does not run, and
`async` is not downleveled.

```typescript
// tsdown.config.ts — Angular library build
import { angular } from '@oxc-angular/vite'
import { defineConfig } from 'tsdown'

export default defineConfig({
  entry: 'src/public-api.ts',
  tsconfig: 'tsconfig.lib.json',
  platform: 'neutral',
  dts: true,
  plugins: [angular({ compilationMode: 'partial' })],
})
```

Name each package that the library imports in the `peerDependencies` or `dependencies` of its
`package.json`: tsdown bundles all others, and an app with a second `@angular/router` or
`@angular/forms` in it fails with NG0201. ng-packagr bundles none.

It also works with plain Rolldown and `rolldown-plugin-dts`, and with
`vite build` (`build.lib`) and a generator that supports Vite, such as
`vite-plugin-dts`. `rolldown-plugin-dts` does not work in Vite. With
`isolatedDeclarations`, list `rolldown-plugin-dts` before `angular()`, as tsdown
does: it reads the code that the plugins before it have made of a file.

The partial declaration of a component lists the directives and pipes that its
template uses, as ngtsc writes them, when the component is standalone or its
NgModule is in the same file. Oxc compiles one file at a time, so it does not
know the NgModule of a component that is declared in **another** file. The file
of the NgModule then gives the component its directives and pipes when it runs
(`ɵɵsetComponentScope`). Such a component works, but a library bundled to one
file is not tree-shakable there: an application keeps the component, and what
its NgModule imports, also when it uses neither. Standalone components, or an
NgModule in the file of its components, avoid that.

The partial declaration of a component whose NgModule is in a function
(`function f() { @NgModule({…}) class M {} … }`) lists no directives or pipes, unless
the component is standalone: the library has to have the NgModule at the top level of
the file.

For the same reason, NG3003 (the template uses a class whose file imports the
component's file, so that its import would close a cycle) is an error only when
the NgModule is in the same file as the component. The cycle has to be in the
imports as they are written: Angular's compiler also counts the ones that it
adds itself to files it has compiled before.

What `imports` names has to be readable from its source or declaration file.
Oxc warns about an entry that it can't read, and lists it as one directive. The
types of an NgModule list an imported name that can't be read as one class, and
leave out any other entry that can't be, with a warning, too.
The same goes for what an imported NgModule exports: without it, a component
does not find the directives and pipes of its template.

`generateDeepReexports` of the `angularCompilerOptions` is not supported, with a warning.
Apps that import from the entry of the library don't need it. ngtsc writes the
components, directives and pipes that an NgModule exports as private exports into the
NgModule's file, for apps that import the NgModule from that file. Without it, their build
says that the class is not exported from there: export the classes in that file.

The plugin does **not** generate the base `.d.ts` itself — a declaration
generator must write them. Like ngtsc, the plugin then adds to each
declaration file only the members of its own source file (two classes with
the same name in different files each get their own), adds the namespace
imports the members use (`import * as i0 from "@angular/core";`, …), and
keeps the file's declaration map in step. What is covered:

| Generator                                                | How                                                              |
| -------------------------------------------------------- | ---------------------------------------------------------------- |
| `rolldown-plugin-dts`, tsdown `dts` with `esm`           | each `.d.ts` module as it loads, before bundling                 |
| tsdown `dts` with `cjs` (tsdown 0.21.9 or later)         | the same, in tsdown's separate `.d.cts` pass                     |
| `.d.ts` assets (`@rollup/plugin-typescript`, `emitFile`) | in `generateBundle`, matched to their source file (see below)    |
| `vite-plugin-dts` with its default `outDir`              | the files it wrote under the build's output dir, matched as well |

A `.d.ts` asset or written file is matched to its source file by its
declaration map when it has one (`declarationMap` in tsconfig): the map names
the source. Without a map, the plugin finds the one layout that fits the
files in that output dir, as `tsc` writes them (an output prefix plus a source
root, such as `vite-plugin-dts`'s `entryRoot`), and takes a file only when its
path is exactly that layout for a source file of the build. A file whose source
is not part of the build, such as a test double next to the library, is left
alone. When none of the files a generator wrote in an output dir can be
matched, the build prints a warning that names the dir.

Not covered:

- declarations written outside the build, such as `vite-plugin-dts` `outDirs`
  outside `build.outDir`, or a `tsc` run of its own (see
  [the next section](#declarations-from-a-tsc-run));
- several layouts in one output dir without declaration maps (for example two
  `vite-plugin-dts` `outDirs` side by side): no layout wins, so turn on
  `declarationMap`;
- `vite-plugin-dts` `rollupTypes` bundles, which only get members when their
  path matches one source file;
- the `.d.cts` of tsdown older than 0.21.9, which has no plugin hooks for that
  pass (the `.d.mts` still gets the members), and of tsdown when the plugin
  comes through `fromVite` (such plugins don't get the `tsdownConfig` hook);
- the `.d.cts` of tsdown when `inputOptions` is an object and the plugin can't
  load `tsdown/config` from the project, which it needs to merge that object
  the way tsdown does.

Files written by another generator (`vite-plugin-dts`) are patched after they
are written, so a tool that reads them earlier in the same build sees them
without the members.

### Rolldown and tsdown, without Vite

There, the plugin has no Vite config to read:

- `workspaceRoot`, by default the `cwd` of the build (tsdown's `cwd`), stands
  for Vite's root: the installed `@angular/core` is looked up from there, and
  `tsconfig.json`, unless the plugin or Rolldown has a `tsconfig`. A relative
  `tsconfig` of the plugin is relative to that `cwd`. The plugin gives it to
  Rolldown, too, unless Rolldown has its own.
- One `angular()` can be for several builds, also at the same time: the root
  config of a tsdown workspace, a list of configs, several formats. Each build
  has its own `cwd`, and so its own `tsconfig.json`, aliases and Angular
  version. A `workspaceRoot` or `tsconfig` given to `angular()` is for all of
  them. The same holds for Vite servers and the `test.projects` of Vitest.
- A library declares the version of `@angular/core` it is built with, as ngtsc
  does, since the linker of an app reads defaults from it. The build warns when
  it does not find one.
- Component styles are compiled as in Vite, with Vite's defaults: Sass, Less and
  Stylus when they are installed, the PostCSS config found from `workspaceRoot`,
  and no `css` options. Files of relative `url()`s are inlined.
- `minifyComponentStyles: 'auto'` minifies the styles of a library, as
  ng-packagr does. In `'full'` mode it follows Rolldown's `output.minify`. The
  browsers are those of Vite's default `build.cssTarget`, and `light-dark()`
  stays as it is.

What an application needs from Vite is missing: `ngDevMode`, `ngJitMode`,
`ngI18nClosureMode` and `ngServerMode` are not defined, the build optimizer does
not run, `async` stays native with zone.js, and there is no SSR manifest. Build
applications with Vite.

### Declarations from a `tsc` run

When the declarations come from a plain `tsc -p tsconfig.lib.json` run,
outside Vite and Rolldown, no plugin hook sees them. Call
`augmentDeclarations` from `@oxc-angular/vite/dts` after `tsc` to add the
members. This entry does not load `vite`.

```js
// scripts/dts.mjs, run as `tsc -p tsconfig.lib.json && node scripts/dts.mjs`
import { augmentDeclarations } from '@oxc-angular/vite/dts'

const result = await augmentDeclarations({ tsconfig: 'tsconfig.lib.json' })
for (const { file, message } of result.warnings) console.warn(`${file}: ${message}`)
for (const { file, message } of result.errors) console.error(`${file}: ${message}`)
if (result.errors.length > 0 || result.missing.length > 0) process.exitCode = 1
```

With `tsconfig`, the files and their output paths come from TypeScript itself
(the `typescript` package installed for the tsconfig's dir), the same way
`tsc` lays them out. So every file `tsc` wrote is found, also the ones only
reached through imports of a `"files": ["src/public-api.ts"]` tsconfig, and
`declarationDir`, `.d.mts`, `newLine: "crlf"` and `mapRoot` are followed.
Options you gave `tsc` on the command line go in `compilerOptions`, in
tsconfig form, with paths relative to `cwd`:

```js
// tsc -p tsconfig.json --declaration --emitDeclarationOnly --outDir types
await augmentDeclarations({ tsconfig: 'tsconfig.json', compilerOptions: { outDir: 'types' } })
```

When such an option is left out but the file is still found, it is patched
as `tsc` wrote it (its line breaks and the map its comment points at are
kept), but members from an earlier run are then kept as they are.

Without TypeScript, pass the output dir and the library's source files
instead. Each declaration file is then matched to its source as in the Vite
build: by its declaration map, else by the one layout of the dir. A file that
matches no source is left alone and listed in `unmatched`. A `declarationDir`
that does not exist, or holds no declaration files, is an error. Pass `tsconfig`
too when decorator values come through `paths` aliases:

```js
await augmentDeclarations({
  declarationDir: 'dist',
  sources: ['src/public-api.ts', 'src/lib/foo.component.ts' /* every .ts file */],
  tsconfig: 'tsconfig.lib.json',
})
```

The result lists the files it changed (`written`), the ones it paired with a
source (`matched`), and the compiler errors (`errors`), also for an entry that
the types of an NgModule leave out; the declaration file of a source with errors
is left as it was. `warnings`, in the form of `errors`, has the entries of an
NgModule that could not be read and that its types list as one class. If one is
a list, an application does not get the classes in it, without any error. A
second run changes nothing. With `tsconfig` and no `sources`, a file that an
incremental `tsc` run did not write again gets fresh members (a selector held in
another file, say), and `missing` lists the files `tsc` would write that are not
there. With `sources`, members already in a file are kept, so start from a clean
output dir. `outFile` builds are not supported.

Members are the same text the Vite build writes (the same compiler, in
partial mode). Templates are read as they are, without the plugin's
`templateTransform`.

## Type Checking

`oxc-ngc` checks the TypeScript of a project and its templates, as `ngc --noEmit` of
Angular 22 does it. The Vite plugin compiles each file on its own and does not check
types, unless you [set `typeCheck`](#type-errors-in-the-vite-plugin).

```bash
npx oxc-ngc -p tsconfig.app.json
npx oxc-ngc -p tsconfig.app.json --watch
```

It takes the arguments of `ngc` and those of TypeScript (`--strict false`),
prints the same text and ends with the same exit code: 0 without errors, 1 with
errors. The path can be that of a directory. A tsconfig with `"files": []` and
`references`, as `ng new` makes it, checks nothing: name the one with the files.

What is reported:

- the errors of TypeScript in all files of the tsconfig and what they import
- type errors in templates and host bindings, as strict as `strictTemplates` and
  the other options in the `angularCompilerOptions` say
- the errors and warnings of Angular itself, with the extended diagnostics

It checks like the `@angular/core` that is installed for the project does, from
Angular 19 to 22: an error, a check or a syntax that came with a later version is
not there. Files are never written, with or without `--noEmit`.

With `--watch` it checks again when a file in the directory of the tsconfig changes, also
behind a link, and a second time only what the change can have an effect on. As with
`ngc -w`, changes in `node_modules`, of `.js` and `.map` files and in other directories,
such as the libraries of a workspace, are not noticed. If something cannot be watched, for
example because the system allows no more watchers, it says so and looks for changes every
few seconds, where `ngc` ends.

For the sources of [angular/components](https://github.com/angular/components),
`oxc-ngc` took 1.1 s of CPU time and 280 MiB of memory, `ngc` 12 s and 600 MiB, for
the same text (Linux x64, Node.js 22, Angular 22.3).

TypeScript 7 decides about types (the port [tsrs](https://crates.io/crates/tsrs_core),
which is in the binding), not the `typescript` that is installed. But what the project
sees of its TypeScript, 5.5 to 6.0, is that of the installed one:

- its libraries (`lib.*.d.ts`), so `Uint8Array` or a member of the DOM is what `ngc`
  takes it for
- the options that it has, their defaults and their values. Those that TypeScript 7 no
  longer has, such as `baseUrl`, `outFile`, `downlevelIteration`, `module: AMD` and
  `moduleResolution: node10`, work as before with TypeScript 5. With TypeScript 6 they
  are the errors that they are there, unless the tsconfig has
  `"ignoreDeprecations": "6.0"`
- the parts of a package that are for some versions of TypeScript (`typesVersions`,
  `types@<5.7`)
- what `import * as name` of a CommonJS module is without `esModuleInterop`

### Type errors in the Vite plugin

```typescript
// vite.config.ts
export default defineConfig({
  plugins: [angular({ tsconfig: 'tsconfig.app.json', typeCheck: true })],
})
```

The plugin then reports what `oxc-ngc` reports for its `tsconfig`, so CI needs only one
of the two. Only `inlineSources` without `sourceMap` is no error in the plugin, as with the
Angular CLI. The tsconfig has to name the files of the app. If it names none and only has
`references`, like the `tsconfig.json` that `ng new` makes, the plugin checks the
`tsconfig.app.json` among them, and has an error if there is none. As with `ngc`, an
error in the TypeScript hides those of the templates, and paths start at the directory of
the tsconfig, which the first line of a report names.

In dev:

- The errors are in the terminal and in an overlay over the page, which has the code of
  the first one and the places of up to ten more. Both follow each edit.
- Vite clears the terminal with a hot update, also for a file that the check does not read,
  such as a global stylesheet. The errors are printed again with the next edit of a file of
  the project. The overlay has them all the time.
- Neither the page nor a hot update waits for the check. The page runs the new code in
  spite of errors, where `ng serve` keeps the last code without one. The first check starts
  when the first page has loaded, or a second after the start without one.
- The overlay lies behind the one that Vite has for compile errors. If you close it, it
  comes back with a reload and with an edit that changes the errors or their places.
  Vite's `server.hmr.overlay: false` turns off both overlays.
- Files of the project outside of Vite's root are watched too, and an edit of one reloads
  the page, also if the file has only types.
- The type checker is a process of its own, which ends with the server. For the client of
  PeerTube (760 TypeScript files, 300 templates) it takes about 350 MB.

In a build:

- An error fails the build before Vite empties the output directory. A warning does not.
- The check runs beside the build, once for all environments and formats. With it,
  `vite build` of that client takes 6.3 s instead of 6.0 s on 4 cores.
- With `vite build --watch`, an error fails the round, and the last output stays. If you
  edit, create or delete a file and that changes the errors, there is a round for all
  environments, also if the file is not in their output, such as one with only types. The
  list below has the exceptions.
- tsdown empties its output directory before the build starts, so an error leaves nothing
  there. With `--watch`, tsdown and Rolldown therefore print the errors and write the
  output. Without it, they fail.

To check builds only:

```typescript
export default defineConfig(({ command }) => ({
  plugins: [angular({ tsconfig: 'tsconfig.app.json', typeCheck: command === 'build' })],
}))
```

Vitest and `vite preview` check nothing. With `fileReplacements`, the types are those of
the files that take the place of others. With `jit: true` there are only the errors of
TypeScript, as in the Angular CLI with `aot: false`.

What to know if other plugins or tools write files:

- Templates are checked as `templateTransform` returns them, and the place of an error is
  that in this text. `oxc-ngc` does not know this option and checks what is in the files.
- The check of a build starts after the `buildStart` of the other plugins, but not of
  those that come after this one and have `order: 'post'` there. It misses what a plugin
  generates later, for example in `transform` or in the build of another environment, and
  an import of it is an error.
- The dev server checks again when a missing file is there. A new file outside of Vite's
  root, or a new template with an extension like `.txt`, needs another edit of the
  project. If there is no error without the file, as when only the `include` of the
  tsconfig names it, this has to be an edit of a file outside of the root.
- If a library of the workspace deletes its output before each build
  (`rm -rf dist && tsc`), the dev server and `vite build --watch` report that it is
  missing, until shortly after it is there again.
- `vite build --watch` does not notice a new file outside of the directory of the tsconfig,
  such as the output of a library that was never built before, or a new template with an
  extension like `.txt`. With `build.watch.chokidar.usePolling`, this is so for each new file
  that no other one needed before. Save a file of the project, too.
- A plugin can start a program after a build, not wait for it, and have it delete and write
  types. `vite build --watch` then builds a few times until nothing changes any more.
- If another plugin fails a round of `vite build --watch`, the types may not be checked
  again before the next round. Save a file that is in the output then.
- Files in the output directory start no round. If the sources are in there too, this is
  so for the `.d.ts` and `.js` files that only the check reads, also if you write them by
  hand.
- As with `oxc-ngc --watch`, changes in `node_modules` are not noticed. Those in the
  packages of a workspace are, but for the `package.json` of a package that has another
  one beside its declarations.

### Differences from `ngc`

Some code is an error in TypeScript 7 and not before, or the other way around, as the
[list of its changes](https://github.com/microsoft/typescript-go/blob/main/CHANGES.md)
says. Besides that:

- **Generic classes in `inject`, `viewChild`, `contentChildren` and the like.** TypeScript 7
  can infer `unknown` for the type arguments of `inject(Config)` where TypeScript 5 and 6
  infer `any`, for example if `Config<T>` has a property `changed: (value: T) => void`.
  Then `inject(Config).value.x` is an error that `ngc` does not have, and as in `ngc`, an
  error of TypeScript in the code of a project keeps its templates from being checked. A
  type argument helps: `inject<Config<any>>(Config)`,
  `contentChildren<Toggle<any>>(Toggle)`.
- **Texts.** Some messages of TypeScript have other words, and the members of a union or
  the properties of an object are listed in another order.
- **Repeated and false reports.** With Angular 19.0 to 20.0, `ngc` repeats an error in the
  syntax of an expression at later ones, and reports the extended diagnostics of a
  `@defer` block twice. `oxc-ngc` has each once. With Angular 20.0 to 22.2, `ngc` can
  warn that a directive with a `*` is not imported (NG8116) when it is. This happens for
  a component that is not exported, if its file is a `.mts` or `.cts` file or if
  something follows the class in the same line. `oxc-ngc` does not warn there. Up to
  Angular 22.1, the second place of an NG8007 in an HTML file can be wrong in `ngc`: it
  is the offset in that file, but in the `.ts` file of the component.
- **Options.** `target: ES5` is checked as `ES2015`, and `alwaysStrict` and
  `allowSyntheticDefaultImports` as if they were `true`. If neither of
  `esModuleInterop` and `allowSyntheticDefaultImports` is on, a call of what
  `await import('name')` returns is an error, though TypeScript 5 allows it if the
  module has a function as its `export =`. With `module: nodenext`, a CommonJS file can
  import an ECMAScript module, which is an error (TS1479) with TypeScript 5.5 to 5.7.
  With `moduleResolution: classic`, packages in `node_modules` are found.
  `moduleSuffixes` are also tried for a file that a `package.json` names with its
  extension (`"types": "./index.d.ts"`).
- **Local compilation.** With `compilationMode: experimental-local`, `ngc` has an error of
  its own (NG11001) for some values in decorators that come from a file that does not
  exist, such as a selector. `oxc-ngc` has the one of a full compilation (NG1010), but
  none for `hostDirectives`.
- **Why a value is wrong.** The error for a value in a decorator is at the same place, but
  the places that explain it can be others.
- **Private types.** A template of a class that no other file can name is checked in a
  copy of its file. If a class of that file with private members, or a `unique symbol`,
  gets there both from the copy and from another file, these are two types.
- **Crashes.** Where `ngc` runs out of stack, it prints only that (TS500). For a value
  or a base class that needs itself, like `const LIST = [A, ...LIST]`, and for a directive
  that is its own host directive, `oxc-ngc` has the error at the place in the class that
  reads it, and still checks the other classes. For tsconfigs that extend each other or
  very long expressions it reports what it finds. If the compiler of Angular throws an
  error, the message is there without the stack trace. `ngc` also ends with TS500, and
  `oxc-ngc` goes on, for an unknown variable in a `@for` block (`let i = $unknown`, since
  Angular 22.2), for a `let` variable of `*ngFor` in the handler of an output that a
  directive on the template of the `*ngFor` has, and for some `?.` that are not needed
  if `strictSafeNavigationTypes` is off (Angular 21.2).
- **Files that only TypeScript can read.** TypeScript finds some errors in the syntax of a
  file only when it checks it, such as `{ [a, b]: 1 }`, `if (a) class B {}` or a decorator
  on a function. With `// @ts-nocheck` or `// @ts-ignore`, `ngc` goes on. Oxc cannot
  parse such a file, so `oxc-ngc` reports that (TS500) and does not check its classes and
  templates.
- **Limits.** `ngc` follows a value 900 to 2,100 levels deep before it runs out of
  stack. `oxc-ngc` stops with that error, or with the one for a value that cannot be
  evaluated, after about 500 files or types of constants (`typeof OTHER`), and after 150
  to 500 calls of functions. The constants of one file are followed as far as `ngc` does
  or farther. A value of more than about 260,000 elements cannot be evaluated either.
- **Libraries.** If `flatModuleOutFile` has the name of the entry file, such as `index.js`
  for `index.ts`, `ngc` does not check the library at all. `oxc-ngc` does.
  `/// <reference no-default-lib="true" />` does not keep the libraries of TypeScript 5
  out.
- **Arguments.** `--help` and `--version` have texts of their own, also as `-h` and `-v`.
  `--checkers <n>` and `--singleThreaded` say how much is done at the same time, as in
  TypeScript 7.
- **Watch mode.** Changes in `.angular`, `.git`, `.hg`, `.nx` and `.svn` are not
  followed. Other directories and files that start with a dot are.
- **Memory.** The type checker reserves about 40 GiB of addresses, not of memory. If a
  limit of the system (`ulimit -v`, `-d` or `-u`) forbids that, `oxc-ngc` says so and
  ends with the exit code 2. `--checkers 1`, with `RAYON_NUM_THREADS=1` in the
  environment, needs less.

### From JavaScript

```typescript
import { TypeCheckProcess } from '@oxc-angular/vite/type-check'

const checker = new TypeCheckProcess({ tsconfig: 'tsconfig.app.json' })
const { diagnostics, exitCode } = await checker.check()

// Later, with the absolute paths of what changed
checker.update({ changed: ['/app/src/main.ts'] })
const next = await checker.check()
checker.close()
```

The type checker runs in a process of its own, which starts with the first
`check()` and ends with this one. If it crashes or runs out of memory, `check()`
rejects with a `TypeCheckCrash`, and the first check after the next change starts
another one. `update()` throws if a path is not absolute. A diagnostic has a code,
category, message and location, with offsets in UTF-16 units; the location of an
error in a template file is in that file.

`files` has the absolute paths of the files that the result depends on, without the
packages in `node_modules`, but with those of the workspace. A new file can change the
result too.

Two options are for projects of the Angular CLI. `fileReplacements` maps the absolute
paths of files to those of the ones that take their place, whose types count wherever
the files are imported. `jit: true` is `aot: false`: only the errors of TypeScript are
reported.

`TypeChecker` of `@oxc-angular/vite/api` is the same without the process. Use it in
a process that does nothing else: a crash of the type checker cannot be caught.

## Vite Plugin Architecture

The Vite plugin consists of these sub-plugins (all named `@oxc-angular/...`):

- **`vite`** - Transforms Angular TypeScript files with their templates and styles, and handles HMR
- **`vite-native-decorators`** - Lowers the decorators of a project without `experimentalDecorators`
- **`vite-bootstrap`** - Makes `platformBrowserDynamic()` a call of `platformBrowser()`, unless the app needs the JIT compiler
- **`vite-file-events`** - Handles files that are created or deleted in dev
- **`vite-glob`** - Reloads the page in dev for a new or deleted file that the `import.meta.glob` of a component finds
- **`vite-dts`** - Augments library `.d.ts` with Ivy type declarations (partial mode)
- **`vite-file-replacements`** - Applies `fileReplacements`
- **`vite-linker`** - Links partially compiled libraries, and keeps what NgModules export where the runtime reads it
- **`vite-jit`** - Serves the templates and styles of classes for JIT, `jit: true` ones too
- **`vite-jit-compiler`** - Serves the runtime compiler in JIT mode
- **`vite-server`** - Sets up server environments (SSR)
- **`vite-optimizer`** - Applies the Angular build optimizer to production builds
- **`vite-style-assets`** - Keeps the files that component styles import out of the source maps of a build
- **`vite-csp-nonce`** - Gives the tags of `index.html` the nonce of its `ngCspNonce`
- **`vite-lazy-routes`** - Names the module of each lazy route in the build of a server
- **`vite-ssr-manifest`** - Provides the manifests of `@angular/ssr`
- **`vite-downlevel-async`** - Downlevels `async` for zone.js
- **`vite-type-check-start`** - Tells when a round of a build that watches begins, with `typeCheck`
- **`vite-type-check`** - Reports type errors with `typeCheck`

### HMR Route

`/@ng/component?c=<component ID>&t=<timestamp>` serves the module of the update
that the event `angular:component-update` announced with this ID and timestamp:
the compiled template and styles. It is empty when there is none, as when the
page loads the component. The ID is `<path relative to the root>@<class name>`,
encoded with `encodeURIComponent`. From Angular 19.1.2 on, the URL is relative
to the one of the component's file (`/src/app/@ng/component?...`).

## Supported Angular Features

### Templates

- Control flow (@if, @for, @switch, @defer)
- Property/attribute/class/style bindings
- Event bindings and two-way binding
- Template references and variables
- Content projection (ng-content)
- Structural directives

A class that `imports` lists under two names (`import {A, A as B}`) is loaded with the
component, not with the `@defer` block that uses it.

### Components

- Standalone components
- Host bindings and listeners
- Input/Output decorators
- Query decorators (ViewChild, ContentChild, etc.)
- View encapsulation modes
- Change detection strategies

In a build, a component lists the directives and pipes that its template uses, as `ngc` writes
them. So the bundle has no others of an NgModule or a list. The file of an NgModule does this for
the components that it declares, and reads their templates for it. If it can't, or if the template
is not HTML, the component lists all that the NgModule gives it.

If the compiler can't read an entry of `imports`, or what an NgModule in it exports, there is a
warning, and the component finds its directives and pipes when it runs, as in dev. That is also so
with the option `templateTransform`, in Storybook, which makes components in the browser, and if you
set `ngJitMode` to `true` in `define`. Do that when the app compiles templates at run time: a build
leaves out what NgModules export otherwise, as `ng build` does.

In dev and in tests the runtime reads `imports`, and it does not see the classes of a list
that has a `forwardRef` around it (`[forwardRef(() => [A, B])]`). The compiler writes
code that resolves such a list first, also when another file exports it. It does not
read the files of all names for this: it misses the list when it has a name like that of
a class (`imports: [Shared]`). The template then has none of its classes. There is a
warning if a file of the project has the `forwardRef` and exports the list by such a
name, but none for a default export, a list of a package, or one that gets the name in
another file. Write the `forwardRef` around each class
(`[forwardRef(() => A), forwardRef(() => B)]`), or give the list another name: `shared`,
`SHARED`, or one that ends in `Imports`, `Components`, `Directives`, `Pipes`, `Modules`
or `Declarations`. Builds and partial mode read all names.

The runtime then also reads what the NgModules in `imports` export. The linker keeps that in
the files of a library that is compiled in full mode. It cannot if the library is
compiled with `supportJitMode: false`, as its files don't have it, or if `linkerExclude`
lists the library. The template then has none of the library's directives and pipes.
Compile the library in partial mode, or don't use these options.

Not supported: `foreignImports` (components of other frameworks in a template). It is internal to
Angular, and the types of `@angular/core` do not have it. A component that uses it is an error.

### Styles

- Inline styles
- External styleUrls
- ViewEncapsulation.Emulated
- CSS attribute selector scoping

### i18n

- External message IDs
- File-based naming

- Legacy message IDs: `enableI18nLegacyMessageIdFormat: true` makes `$localize` messages carry them,
  for translation files keyed by legacy IDs. Off by default, as in the `tsconfig.json` that `ng new`
  generates. (`ngc` has them on when the tsconfig does not say.)
- `i18nPreserveWhitespaceForLegacyExtraction: false` computes message IDs without insignificant
  whitespace, for translations extracted with that option.
- `i18nNormalizeLineEndingsInICUs: true` reads CRLF in the switch value of an ICU of a `templateUrl`
  file as LF, for translations extracted with that option.

The Vite plugin takes these three from the tsconfig, and has options of the same names.

## Platform Support

Pre-built binaries for:

| Platform | Architecture            |
| -------- | ----------------------- |
| macOS    | Apple Silicon (aarch64) |
| macOS    | Intel (x86_64)          |
| Windows  | x86_64                  |
| Windows  | aarch64                 |
| Linux    | x86_64 (glibc)          |
| Linux    | x86_64 (musl)           |
| Linux    | aarch64 (glibc)         |
| Linux    | aarch64 (musl)          |

## Requirements

- Node.js 20.19.0+ or 22.12.0+
- Vite 8.0.0+ (for Vite plugin), but 8.0.1+ for an app with zone.js that the dev server renders, as
  8.0.0 cannot load the helpers of `async` functions there ("module is not defined")
- Angular 19.0+; the plugin warns of an older one

## Development

```bash
# Build native bindings
pnpm run build:native

# Build TypeScript
pnpm run build:ts

# Run tests
pnpm test

# Run E2E tests
pnpm run test:e2e
```

### Build Features

| Feature              | Description                         |
| -------------------- | ----------------------------------- |
| `allocator`          | Use MiMalloc for better performance |
| `cross_file_elision` | Enable cross-file import analysis   |

```bash
# Build with all features
pnpm run build-dev --features allocator,cross_file_elision --release
```

## Project Structure

```
napi/angular-compiler/
├── src/
│   ├── lib.rs              # NAPI bindings (Rust)
│   └── typecheck.rs        # `TypeChecker`
├── bin/oxc-ngc.js
├── index.js, index.d.ts    # Generated bindings (`@oxc-angular/vite/api`)
├── vite-plugin/
│   ├── index.ts            # Main plugin (`@oxc-angular/vite`)
│   ├── dts-augment.ts      # `@oxc-angular/vite/dts`
│   ├── angular-*-plugin.ts # Sub-plugins
│   ├── type-check/         # `oxc-ngc`, and the process of `@oxc-angular/vite/type-check`
│   └── utils/
├── test/                   # Vitest tests
├── e2e/
│   ├── app/, tests/        # Playwright tests
│   ├── compare/            # Comparison test runner
│   └── ngtsc-specs/        # Specs of ngtsc
└── package.json
```

## Related

- [oxc](https://github.com/oxc-project/oxc) - The Oxidation Compiler
- [Angular](https://angular.dev) - Angular framework
- [@angular/compiler](https://www.npmjs.com/package/@angular/compiler) - Official Angular compiler

## License

[MIT](LICENSE), apart from the code ported from TypeScript and the type checker
[tsrs](https://crates.io/crates/tsrs_core) in the native packages: these are under the Apache License 2.0. So
the packages declare `MIT AND Apache-2.0`. [Code of other projects](licenses/README.md) has their notices.
