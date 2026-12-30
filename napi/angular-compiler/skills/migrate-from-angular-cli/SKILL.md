---
name: migrate-from-angular-cli
description: >-
  Moves an Angular app or library from the builders of the Angular CLI (ng serve, ng build, ng test, @angular/build,
  @angular-devkit/build-angular, webpack, Karma, ng-packagr) to Vite with the plugin @oxc-angular/vite, and proves
  that the result does the same. Covers angular.json, vite.config, type checking, Vitest, SSR and prerendering, i18n,
  service workers, libraries and workspaces. Use it when someone wants to migrate or convert an Angular project to
  Vite, Oxc or @oxc-angular/vite, to replace the Angular CLI build, to go from Karma or Jasmine to Vitest with this
  plugin, or to replace @analogjs/vite-plugin-angular, and when such a migration is half done and something does not
  work.
license: MIT
compatibility: >-
  @oxc-angular/vite 0.1 or later, Angular 19 to 22, Vite 8 (Node.js 20.19+ or 22.12+), npm or pnpm. For tests
  Vitest 4.1 or 5 (5 needs Node.js 22.12+, 24 or 26+). To check the result, a browser that the agent can drive.
---

# Migrate from the Angular CLI to `@oxc-angular/vite`

After the migration `vite` is the dev server, `vite build` makes the build and Vitest runs the tests. The root of the
project has an `index.html` and a `vite.config.mts`. `ng generate` and `ng update` go on working, so `angular.json`
stays.

## Rules

- Do what the user asked for, and no more. Do not commit, push, publish or deploy unless the user wants it.
- Start from a clean `git status`, apart from the installation of this package. Ask about other changes.
- Leave the CLI setup until step 11, to compare: `angular.json`, `src/index.html`, its packages, the old test setup.
  Ask before you remove any of it. Only Karma has to go before Vitest can come (step 8).
- Do not change the code of the app, except where a step or a reference here says so. If the build seems to need that,
  look at the [symptoms](#symptoms) first.
- Use the package manager whose lockfile is there. The commands here are for npm.
- Report only what you ran and saw.

## 1. Can this project be migrated?

Before any change, stop and tell the user if you find one of these:

- **`@angular/core` older than 19.** The plugin does not support it. First `ng update` to 19 or later.
- **A webpack config** (`@angular-builders/custom-webpack`, or the `browser` builder with one), or another builder of
  a third party, such as `@angular-builders/custom-esbuild`. Its loaders and plugins do not run in Vite. For `define`,
  `external` and file loaders there are options ([angular-json.md](references/angular-json.md)), and an
  `indexHtmlTransformer` is Vite's hook `transformIndexHtml`. List what remains.
- **Not tried:** Module Federation and Native Federation (`federation.config.*`, `loadRemoteModule`), applications of
  Analog (`@analogjs/platform`), and Nx, but for its folder layout ([workspaces.md](references/workspaces.md#nx)).
- **`security.autoCsp`** or another option on [this list](references/angular-json.md#what-has-no-equivalent), if the
  project depends on it.

Compare `node -v`, `engines`, `.nvmrc` and the Node.js of CI and Docker with `compatibility` above.

## 2. Take stock

Read `angular.json`, `package.json`, all tsconfigs, and the files that `index` and `browser` (in old builders `main`)
of the target `build` name. Here these two are `src/index.html` and `src/main.ts`. Note:

- for each project its `root`, its `sourceRoot` and the builder of each target;
- the options of `build`, `serve` and `test`, for **each** configuration in use. A later configuration replaces the
  whole value of an option, also of a list or an object such as `define`;
- `angularCompilerOptions`, `paths` and `baseUrl`, also of the tsconfigs that others extend;
- every place that names the output folder, a file in it, or a command of the CLI. Replace `dist/` by the `outputPath`
  of the project:

```bash
grep -rnIE "dist/|\.angular/|\b(ng|nx) (build|serve|test|run|e2e|lint|deploy|extract-i18n)\b|ng-packagr|@angular/build|@angular-devkit/build-angular|3rdpartylicenses|stats\.json|bundle generation|\b(main|polyfills|styles|chunk)\b[^ /]*\.(js|css)\b" \
  --exclude-dir={node_modules,dist,.git,.angular} --exclude='*lock*' .
```

Read a reference if the project has what it is for, and only the parts that you need:

<!-- prettier-ignore -->
| The project has | Read |
| --- | --- |
| options that step 7 does not have: `scripts`, `assets` outside of `public`, `define`, `loader`, `proxyConfig`, `baseHref`, `budgets`, Tailwind, … | [references/angular-json.md](references/angular-json.md) |
| `require('…')` in the code of the app | [references/plugins.md](references/plugins.md#require) |
| Karma, Jasmine, zone.js in tests, `providersFile`, coverage, tests in a browser, Analog, end-to-end tests | [references/tests.md](references/tests.md) |
| `@angular/ssr`, `server`, `ssr`, `outputMode`, `prerender` | [references/ssr.md](references/ssr.md) |
| `i18n` or `localize` in `angular.json`, translation files | [references/i18n.md](references/i18n.md) |
| `serviceWorker`, `ngsw-config.json` | [references/service-worker.md](references/service-worker.md) |
| a library, more than one project, Storybook, Nx | [references/workspaces.md](references/workspaces.md) |

Then tell the user your plan in a few lines, with what will not be the same, such as the budget `anyComponentStyle`
that `ng new` writes into every project.

## 3. Baseline

Before you change a file, run what CI runs, with the CLI: `npx ng build` and `npx ng test --watch=false`. Copy the
output folder to a place outside of the project. Note the files with their sizes, the warnings, the number of tests
that passed, failed and were skipped, and what some pages show with `ng serve`, a lazy route included. If something
fails already, tell the user.

## 4. Install

```bash
npm i -D @oxc-angular/vite vite@^8
```

With SCSS or Sass files add `sass-embedded@^1`, with Less files `less`: they came with `@angular/build`. Vite 8 wants
Sass 1, and `npm i -D sass-embedded` alone gives 2. If the project already has `sass`, add it nevertheless: Vite takes
`sass-embedded` when both are there, and the CSS is the same. Vite runs `sass` on its main thread, so with many SCSS
files a build can take twice as long, and in dev an edit of a theme of Angular Material takes three seconds, not one.

If npm stops with `ERESOLVE`, the packages of the CLI do not allow Vite 8 or, later, Vitest 5. Put
`legacy-peer-deps=true` into `.npmrc` until they are gone (step 11).

## 5. `index.html`

Vite starts from an `index.html` in the root of the project. Copy `src/index.html` there. Add a `<link>` for each
entry of `styles` at the end of the `<head>`, in their order, and at the end of the `<body>` the script of `browser`.
The paths start with `/`:

```html
<link rel="stylesheet" href="/src/styles.scss" />
<!-- … -->
<script type="module" src="/src/main.ts"></script>
```

For the stylesheet of a package, write the path of the file in `/node_modules/`. An entry such as
`the-package/editor.css` can be a name in the `exports` of its `package.json`: take the file from there. If a build
says that one of these files `doesn't exist at build time`, the path is wrong and the styles are missing. For a link
that was there before, to a file of `assets`, the message is harmless: check that the file is in the output.

## 6. `src/main.ts`

Import each entry of `polyfills` at the top, in the same order and before all other imports:

```typescript
import 'zone.js'
import '@angular/localize/init'
```

With SSR, `@angular/localize/init` is also the first line of `src/main.server.ts`. If the project has translations,
leave it out of both files: the plugin of [i18n.md](references/i18n.md) adds it.

If `polyfills` is only a file of the project, change nothing here: `src/polyfills.ts` gets a script of its own in
`index.html`, before that of `src/main.ts`. Leave `polyfills` in `angular.json`: `ng build` is only bigger then.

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
      inlineStylesExtension: 'scss', // `inlineStyleLanguage`
      fileReplacements: mode === 'production' ? production : [],
    }),
  ],
  server: { port: 4200 }, // As `ng serve`; Vite has 5173
  // `outputPath`: the folder that the CLI writes, so that a deployment finds the files
  build: { outDir: 'dist/shop/browser' },
}))
```

- `vite` has the mode `development`, `vite build` has `production`, Vitest has `test`. If `angular.json` replaces
  files for `development`, use those in every mode but `production`.
- The `angularCompilerOptions`, `paths` and `baseUrl` come from the tsconfig. Nothing has to be repeated here.

Go on when `npx vite build` ends without an error or a warning about options, and `npx vite` shows the page.

## 8. Tests

- With a **Vitest config of its own**, for example with Analog, leave the tests as they are: they do not depend on the
  build.
- With **Karma** too, `ng test` goes on working beside Vite. If the user wants Vitest now, do step 10 for `vite` and
  `vite build` before, then [tests.md](references/tests.md#karma-and-jasmine).
- With the builder **`@angular/build:unit-test`**, `vitest` and `jsdom` are there already. But Angular 20 has Vitest 3:
  install `vitest@^5`, or `vitest@^4.1` if `@angular/build` stays for a library.

1. In the config, import `defineConfig` from `vitest/config`, and add:

   ```typescript
   test: {
     globals: true,
     environment: 'jsdom',
     include: ['src/**/*.{spec,test}.ts'],
     setupFiles: ['src/test-setup.ts'],
   },
   ```

2. Write `src/test-setup.ts`, under another name if `ng test` has a file of this name. If the project has
   `@angular/localize`, its first line is `import '@angular/localize/init'`. With zone.js, read
   [tests.md](references/tests.md#zonejs).

   ```typescript
   import { getTestBed } from '@angular/core/testing'
   import { BrowserTestingModule, platformBrowserTesting } from '@angular/platform-browser/testing'

   getTestBed().initTestEnvironment(BrowserTestingModule, platformBrowserTesting(), {
     errorOnUnknownElements: true,
     errorOnUnknownProperties: true,
   })
   ```

3. Add that file to `include` in `tsconfig.spec.json`, and to `exclude` in `tsconfig.app.json` if that includes all of
   `src`.
4. Run `npx oxc-ngc -p tsconfig.spec.json`, since Vitest checks no types, and `npx vitest run`.

## 9. Scripts, CI, Docker

In `package.json`: `"start": "vite"`, `"build": "vite build"`, `"preview": "vite preview"` (not with SSR),
`"test": "oxc-ngc -p tsconfig.spec.json && vitest run"`. `ng build --watch --configuration development` is
`vite build --watch --mode development`, with the [lines for this mode](references/angular-json.md#configurations):
without the mode, it has the values of production. Then go through the places of step 2:

- Scripts and styles have other names, and are in `assets/` and not next to `index.html`: a cache rule for `main-*.js`
  has to be one for `assets/`. If a script moves or deletes the folder `assets` of the app, set
  `build: { assetsDir: '' }`. A cache of `.angular/cache` in CI can go.
- The task `start` in `.vscode/tasks.json` waits for a text of the CLI. Its `endsPattern` has to be `ready in`. The
  task `test` waits for one, too, and the entry `ng test` in `launch.json` opens the page of Karma: with Vitest, remove
  both.

## 10. Prove it

- [ ] `npm run build` ends with 0. The files of `public` and `assets` are where they were. The scripts that
      `index.html` loads are about as big as before, some percent more is normal. An app with NgModules can get a
      third bigger ([symptoms](#symptoms)).
- [ ] `npx vite` in a browser: the start page, a lazy route, the same route loaded by its URL, a form or a click. The
      console is empty, and the page has no `<vite-error-overlay>` and no `<angular-type-errors>`.
- [ ] `npx vite preview` in a browser, or with SSR the server of the build: the same, and the dark mode if there is one.
- [ ] An edit of a template shows up without a reload.
- [ ] Write `{{ doesNotExist }}` into a template: `npx vite build` fails with TS2339 and leaves the last output,
      and `npx vite` shows the error over the page. Undo it, and check with `git diff`.
- [ ] `npm test` has the numbers of the baseline.
- [ ] Every other configuration in use, and the checks of each reference that you read.

Without a browser, say in the report that nobody has looked at the pages.

## 11. Clean up, if the user agrees

Show the result first. Then ask about each of these, and run step 10 again:

- Delete `src/index.html`, and set `index` of the target `build` in `angular.json` to `index.html`. Schematics such as
  `ng add @angular/material` look there. Search for its path first: a test can read it.
- `npm uninstall @angular/build` (or `@angular-devkit/build-angular`), and Karma with its plugins. Not if something
  still needs them: `ng test`, `ng extract-i18n`, a library, Storybook, Analog. When they are gone, take
  `legacy-peer-deps` out of `.npmrc`, and run `npm install`.
- What only the CLI used, such as `proxy.conf.json` with its `proxyConfig`, and `karma.conf.js` with the target `test`.
- `@angular/cli`, `@angular/compiler-cli` and `angular.json` **with the targets `build` and `serve`** stay: without
  them, `ng update` fails or skips migrations.

## Symptoms

There are more in the references: for stylesheets and the options of `angular.json` in
[angular-json.md](references/angular-json.md#symptoms), and for tests and workspaces.

<!-- prettier-ignore -->
| Symptom | Cause and fix |
| --- | --- |
| `Failed to resolve import "@app/…"` or `"src/app/…"`, in dev or in tests only | `angular()` in that config has no `tsconfig`, with which it reads `paths` and `baseUrl`. Or an entry of `paths` ends in `.d.ts`, with which it does not read them: write it without the extension, TypeScript still finds the file |
| `Tsconfig not found` | `tsconfig` is relative to the working directory: `join(import.meta.dirname, 'tsconfig.app.json')` |
| `Preprocessor dependency "sass-embedded" not found` | `npm i -D sass-embedded@^1` |
| `[MISSING_EXPORT] "X" is not exported by …`, and `X` is an interface or a type | The tsconfig has `emitDecoratorMetadata`, and `X` is the type of a member that has a decorator of the project. Vite compiles each file alone, so it does not know that `X` is only a type. Set `emitDecoratorMetadata` to `false`: Angular does not need it. If other code reads `design:type` or `design:paramtypes`, write `import type { X }` instead |
| `[lightningcss minify] …` fails the build | The CSS has a mistake that the CLI lets through. Show the user the place, and correct it if they agree: `Unexpected token BadUrl` wants quotes, `url("#{$icon}")`, which the CLI adds in imported files. `css: { lightningcss: { errorRecovery: true } }` makes it a warning, but the rule can lose more than the mistake, also what is right and stands before it. Compare it in the output |
| `TS2571`, `TS2345`, `TS2322` or `TS2339` with `unknown` or `{}`, but `npx ngc -p tsconfig.app.json --noEmit` has no error | TypeScript 7 infers `unknown` for a generic class in `inject()`, `viewChild()`, `contentChildren()` and the like. Name the type: `inject<Config<any>>(Config)` |
| An edit in a lazy component does nothing in dev, without an error | The app calls `enableProdMode()` in dev, too. `ng serve` does the same then |
| The scripts are a quarter bigger or more | All that an NgModule imports or exports stays, used or not, and so does `CommonModule` in a component. If the user agrees to that edit, name the classes that are used, `NgIf` and `MatList` and not `CommonModule` and `MatListModule`. Since Angular 21, `ng generate @angular/core:common-to-standalone` does it for components |

If nothing fits, make the smallest project that still has the problem, and tell the user. It can be a bug of the
plugin: <https://github.com/voidzero-dev/oxc-angular-compiler/issues>.

## Report

Tell the user: what works, with the numbers before and after (build time, size, tests); what is different now, for
them and for CI; what has no equivalent, and what you did about it; which code of the app you changed, and why; what
you could not check. End with what can be removed, as a question.
