---
name: migrate-from-angular-cli
description: >-
  Moves an Angular app or library from the builders of the Angular CLI (ng serve, ng build, ng test,
  @angular/build, @angular-devkit/build-angular, webpack, Karma, ng-packagr) to Vite with the plugin
  @oxc-angular/vite, and proves that the result does the same. Covers angular.json, vite.config,
  type checking, Vitest, SSR and prerendering, i18n, service workers, libraries and workspaces. Use
  it when someone wants to migrate or convert an Angular project to Vite, Oxc or @oxc-angular/vite,
  to replace the Angular CLI build, to go from Karma or Jasmine to Vitest with this plugin, or to
  replace @analogjs/vite-plugin-angular, and when such a migration is half done and something does
  not work.
license: MIT
compatibility: >-
  Angular 19 to 22, Vite 8 (Node.js 20.19+ or 22.12+), Vitest 5 for tests (Node.js 22.12+, 24 or
  26+), npm or pnpm. To check the result, a browser that the agent can drive.
---

# Migrate from the Angular CLI to `@oxc-angular/vite`

After the migration `vite` is the dev server, `vite build` makes the build and Vitest runs the tests. The
root of the project has an `index.html` and a `vite.config.mts`. The code of the app stays as it is.
`ng generate` and `ng update` go on working, so `angular.json` stays too.

## Rules

- Do what the user asked for, and no more. Do not commit, push, publish or deploy unless the user
  wants it.
- Start from a clean `git status`. If the user has changes there, ask what to do with them.
- Leave the CLI setup working until step 11: `angular.json`, `src/index.html`, its packages, the old
  test setup. You need it to compare. Ask before you remove any of it.
- Do not change the code of the app, except where a step here says so. If the build seems to need
  that, look at the [symptoms](#symptoms) first.
- Use the package manager whose lockfile is there. The commands here are for npm.
- Report only what you ran and saw.

## 1. Can this project be migrated?

Before any change, stop and tell the user if you find one of these:

- **`@angular/core` older than 19.** Standalone components of 17 and 18 do not work with this compiler,
  and a build does not say so. First `ng update` to 19 or later.
- **A webpack config** (`@angular-builders/custom-webpack`, or the `browser` builder with one). Nothing can
  be copied. List its loaders, plugins and aliases, with what each would be in Vite.
- **Another builder of a third party**, such as `@angular-builders/custom-esbuild`. esbuild plugins do not
  run in Vite. For `define`, `external` and file loaders there are options
  ([angular-json.md](references/angular-json.md)), and an `indexHtmlTransformer` is Vite's hook
  `transformIndexHtml`. List what remains.
- **Module Federation or Native Federation** (`federation.config.*`, `loadRemoteModule`). Not tried. Host
  and remotes share one Angular, so moving one of them needs a decision.
- **`nx.json`.** Only its folder layout was tried ([workspaces.md](references/workspaces.md#nx)).
- **`@analogjs/platform`.** An application of Analog has its own routes and server. Not for this skill.
- **Something without an equivalent**, such as `security.autoCsp` or a budget for `anyComponentStyle`
  ([list](references/angular-json.md#what-has-no-equivalent)). Ask if the project can do without it.

Compare `node -v`, `engines`, `.nvmrc` and the Node.js of CI and Docker with `compatibility` above.

## 2. Take stock

Read `angular.json`, `package.json`, `src/index.html`, `src/main.ts` and all tsconfigs. Note:

- for each project its `root` and the builder of each target;
- the options of `build`, `serve` and `test`, for **each** configuration in use. A later configuration
  replaces the whole value of an option, also of a list or an object such as `define`;
- `angularCompilerOptions`, `paths` and `baseUrl`, also of the tsconfigs that others extend;
- every place that names the output folder or a command of the CLI:

```bash
grep -rnIE "dist/|\b(ng|nx) (build|serve|test|run|e2e|lint|deploy|extract-i18n)\b|ng-packagr|@angular/build|@angular-devkit/build-angular|3rdpartylicenses|stats\.json|(main|polyfills|styles|chunk)\)?-" \
  --exclude-dir={node_modules,dist,.git,.angular} --exclude='*lock*' .
```

Read a reference if the project has what it is for:

| The project has                                                                                                                                   | Read                                                         |
| ------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------ |
| options that step 7 does not have: `scripts`, `assets` outside of `public`, `define`, `loader`, `proxyConfig`, `baseHref`, `budgets`, Tailwind, … | [references/angular-json.md](references/angular-json.md)     |
| Karma, Jasmine, zone.js in tests, `providersFile`, coverage, tests in a browser, Analog, end-to-end tests                                         | [references/tests.md](references/tests.md)                   |
| `@angular/ssr`, `server`, `ssr`, `outputMode`, `prerender`                                                                                        | [references/ssr.md](references/ssr.md)                       |
| `i18n` or `localize` in `angular.json`, translation files                                                                                         | [references/i18n.md](references/i18n.md)                     |
| `serviceWorker`, `ngsw-config.json`                                                                                                               | [references/service-worker.md](references/service-worker.md) |
| a library, more than one project, Storybook, Nx                                                                                                   | [references/workspaces.md](references/workspaces.md)         |

Then tell the user your plan in a few lines, with what will not be the same.

## 3. Baseline

Before you change a file, run what CI runs, with the CLI: `npx ng build` and
`npx ng test --watch=false`. Copy the output folder to a place outside of the project. Note the files
with their sizes, the warnings, the number of tests that passed, failed and were skipped, and what
some pages show with `ng serve`, a lazy route included. If something fails already, tell the user.

## 4. Install

```bash
npm i -D @oxc-angular/vite vite@^8
```

- With SCSS or Sass files add `sass@^1`, with Less files `less`: they came with `@angular/build`.
  Vite 8 wants Sass 1, and `npm i -D sass` alone gives 2.
- For SSR **with** zone.js take `vite@~8.3.8` ([why](references/ssr.md#zonejs)).

## 5. `index.html`

Vite starts from an `index.html` in the root of the project. Copy `src/index.html` there. Add a `<link>` to
the `<head>` for each entry of `styles`, in their order, and at the end of the `<body>` the script of
`browser` (`main` in old builders). The paths start with `/`:

```html
<link rel="stylesheet" href="/src/styles.scss" />
<!-- … -->
<script type="module" src="/src/main.ts"></script>
```

The stylesheet of a package is `/node_modules/<package>/<file>.css`.

## 6. Polyfills

Import each entry of `polyfills` at the top of `src/main.ts`, in the same order and before all other
imports. The list in `angular.json` can stay, for the CLI:

```typescript
import 'zone.js'
import '@angular/localize/init'
```

## 7. `vite.config.mts`

Leave out what the project does not have:

```typescript
import { angular } from '@oxc-angular/vite'
import { defineConfig } from 'vite'

const production = [
  { replace: 'src/environments/environment.ts', with: 'src/environments/environment.prod.ts' },
]

export default defineConfig(({ mode }) => ({
  plugins: [
    angular({
      // `tsConfig` of angular.json. The tsconfig.json of `ng new` does not do: it names no files
      tsconfig: 'tsconfig.app.json',
      // Type errors, those of templates too: in the terminal, over the page, and as a failed build
      typeCheck: true,
      // `inlineStyleLanguage`
      inlineStylesExtension: 'scss',
      // The option of that name in the angularCompilerOptions
      strictInjectionParameters: true,
      fileReplacements: mode === 'production' ? production : [],
    }),
  ],
  // `paths` and `baseUrl` of the tsconfig
  resolve: { tsconfigPaths: true },
  // The port of `ng serve`; Vite has 5173
  server: { port: 4200 },
  // `outputPath`: the folder that the CLI writes, so that a deployment finds the files
  build: { outDir: 'dist/shop/browser' },
}))
```

- `vite` has the mode `development`, `vite build` has `production`, Vitest has `test`. If
  `angular.json` replaces files for `development`, use those in every mode but `production`.
- The checks of the `angularCompilerOptions`, such as `strictTemplates` and `extendedDiagnostics`, come
  from the tsconfig. Options that change the output, such as `preserveWhitespaces`, do not: if the
  tsconfig has one, the plugin warns and names its own option for it. Set that.

Go on when `npx vite build` ends without an error or a warning about options, and `npx vite` shows the page.

## 8. Tests

With Karma or a big test suite this can wait: `ng test` goes on working beside Vite. Ask the user.
Otherwise, for the builder `@angular/build:unit-test`, which has `vitest` and `jsdom` already:

1. In the config, import `defineConfig` from `vitest/config`, and add:

   ```typescript
   test: {
     globals: true,
     environment: 'jsdom',
     include: ['src/**/*.{spec,test}.ts'],
     setupFiles: ['src/test-setup.ts'],
     // Only for Vitest 5: its cache does not notice an edit of a template or stylesheet
     fsModuleCache: false,
   },
   ```

2. Write `src/test-setup.ts`. With `@angular/localize/init` in `src/main.ts`, import it here too, as
   the first line. With zone.js, read [tests.md](references/tests.md#zonejs).

   ```typescript
   import { getTestBed } from '@angular/core/testing'
   import { BrowserTestingModule, platformBrowserTesting } from '@angular/platform-browser/testing'

   getTestBed().initTestEnvironment(BrowserTestingModule, platformBrowserTesting(), {
     errorOnUnknownElements: true,
     errorOnUnknownProperties: true,
   })
   ```

3. Add that file to `exclude` in `tsconfig.app.json` and to `include` in `tsconfig.spec.json`.
4. Run `npx oxc-ngc -p tsconfig.spec.json`, since Vitest checks no types, and `npx vitest run`.

## 9. Scripts, CI, Docker

In `package.json`: `"start": "vite"`, `"build": "vite build"`, `"preview": "vite preview"`,
`"test": "oxc-ngc -p tsconfig.spec.json && vitest run"`. Then go through the places of step 2. Scripts
and styles have other names, and are in `assets/` and not next to `index.html`: a cache rule for
`main-*.js` has to be one for `assets/`.

## 10. Prove it

- [ ] `npm run build` ends with 0. The files of `public` and `assets` are where they were. The
      JavaScript is about as big as before (some percent more is normal).
- [ ] `npx vite` in a browser: the start page, a lazy route, the same route loaded by its URL, a form
      or a click. The console is empty, and the page has no `<vite-error-overlay>` and no
      `<angular-type-errors>`.
- [ ] `npx vite preview` in a browser: the same, with the values of production.
- [ ] An edit of a template shows up without a reload.
- [ ] Write `{{ doesNotExist }}` into a template: `npx vite build` fails with TS2339 and leaves the last
      output alone, and `npx vite` shows the error over the page. Undo it, and check with `git diff`.
- [ ] `npm test` has the numbers of the baseline.
- [ ] Every other configuration in use, and the checks of each reference that you read.

Without a browser, say in the report that nobody has looked at the pages.

## 11. Clean up, if the user agrees

Show the result first. Then ask about each of these, and run step 10 again:

- Delete `src/index.html`, and set `index` of the target `build` in `angular.json` to `index.html`.
  Schematics such as `ng add @angular/material` look there.
- `npm uninstall @angular/build` (or `@angular-devkit/build-angular`), and Karma with its plugins. Not if
  something still needs them: `ng test`, `ng extract-i18n`, a library, Storybook.
- `@angular/cli`, `@angular/compiler-cli` and `angular.json` **with its targets** stay: without them,
  `ng update` fails or skips migrations.

## Symptoms

| Symptom                                                                       | Cause and fix                                                                                                                                  |
| ----------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| `Failed to resolve import "@app/…"` or `"src/app/…"`, in dev or in tests only | Vite does not read `paths` and `baseUrl` by itself: `resolve: { tsconfigPaths: true }`                                                         |
| `tsconfig.json has no files`                                                  | `tsconfig: 'tsconfig.app.json'`                                                                                                                |
| `Tsconfig not found`                                                          | `tsconfig` is relative to the working directory: `join(import.meta.dirname, 'tsconfig.app.json')`                                              |
| `Preprocessor dependency "sass-embedded" not found`                           | `npm i -D sass@^1`                                                                                                                             |
| `vite build --mode development` is minified, without `window.ng`              | The mode does not change `NODE_ENV`: [Configurations](references/angular-json.md#configurations)                                               |
| `needs to be compiled using the JIT compiler` in dev                          | A package with Angular classes is in `optimizeDeps.exclude`: take it out                                                                       |
| `JIT compiler unavailable`, in a web worker of a build                        | [Web workers](references/angular-json.md#web-workers) need plugins of their own                                                                |
| The proxy answers with `index.html`, or the backend gets the old path         | Globs and `pathRewrite` do nothing in Vite, without a word: [Proxy](references/angular-json.md#proxy)                                          |
| What an NgModule of a library exports is missing in the build, without error  | The library was built with `--configuration development`: build it for production first                                                        |
| The bundle is a quarter bigger or more                                        | A component that imports `CommonModule` keeps all of it: `ng generate @angular/core:common-to-standalone`, if the user agrees to edits in code |
| Every page is a 400 (SSR), or a page is empty offline (service worker)        | [ssr.md](references/ssr.md#srcserverts), [service-worker.md](references/service-worker.md)                                                     |

If nothing fits, make the smallest project that still has the problem, and tell the user. It can be a bug
of the plugin: <https://github.com/voidzero-dev/oxc-angular-compiler/issues>.

## Report

Tell the user: what works, with the numbers before and after (build time, size, tests); what is
different now, for them and for CI; what has no equivalent, and what you did about it; which code of the
app you changed, and why; what you could not check. End with what can be removed, as a question.
