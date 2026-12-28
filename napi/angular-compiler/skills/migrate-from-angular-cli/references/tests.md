# Tests

Vitest runs the specs with the same `vite.config.mts`. The results were those of `ng test` for a
project without zone.js, one with it, and one that came from Karma and Jasmine.

- [What `ng test` does by itself](#what-ng-test-does-by-itself), [options](#options-of-the-builder-unit-test)
- [zone.js](#zonejs), [tests in a browser](#tests-in-a-browser)
- [Karma and Jasmine](#karma-and-jasmine), [Analog](#analogjsvite-plugin-angular),
  [end-to-end and component tests](#end-to-end-and-component-tests)
- [Symptoms](#symptoms)

## What `ng test` does by itself

The builder `@angular/build:unit-test` starts Vitest, too, and sets it up. Without it, the config and the
setup file of step 8 do that:

| `ng test`                                                             | With Vitest directly                                                                                                                                        |
| --------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------- |
| calls `initTestEnvironment`                                           | `src/test-setup.ts`. Without `errorOnUnknownElements` and `errorOnUnknownProperties` a wrong template is only a message in the console, and the test passes |
| `globals`                                                             | `globals: true`, and `"types": ["vitest/globals"]` in `tsconfig.spec.json`. Angular destroys the components after a test only with it                       |
| jsdom, or happy-dom if it is installed                                | `environment: 'jsdom'`. Vitest's own default is `node`                                                                                                      |
| takes the specs below `sourceRoot`                                    | `include: ['src/**/*.{spec,test}.ts']`. Without it, Vitest also takes `e2e/*.spec.ts` of Playwright                                                         |
| checks the types of the specs and their templates                     | `oxc-ngc -p tsconfig.spec.json`. `typeCheck` of the plugin does nothing in Vitest                                                                           |
| `define`, `fileReplacements`, styles of `buildTarget` (`development`) | The same options in `vite.config.mts`. The mode is `test`, so do not tie the files of `development` to `mode === 'development'`                             |
| `isolate: false`                                                      | Vitest's default is `true`. The results are the same, only slower                                                                                           |

## Options of the builder `unit-test`

| `angular.json`                                                        | `test` in `vite.config.mts`                                                                                                                                                                                                |
| --------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `setupFiles`                                                          | `setupFiles: ['src/test-setup.ts', …yours]` and `sequence: { setupFiles: 'list' }`: the CLI runs them in order, Vitest at the same time                                                                                    |
| `polyfills`                                                           | Import them first in `src/test-setup.ts`                                                                                                                                                                                   |
| `providersFile`                                                       | [Below](#providersfile)                                                                                                                                                                                                    |
| `coverage`, `coverageReporters`, `coverageInclude`, `coverageExclude` | `npm i -D @vitest/coverage-v8`, `vitest run --coverage`, `coverage: { reporter: […], include: […], exclude: […], reportsDirectory: 'coverage/<project>' }`. The numbers differ a little, so a threshold may have to change |
| `browsers`                                                            | [Tests in a browser](#tests-in-a-browser)                                                                                                                                                                                  |
| `runnerConfig` with a `vitest-base.config.ts`                         | Move its content to `test`. Not tried                                                                                                                                                                                      |

`ng test --watch=false` is `vitest run`, `--include` is a part of the path (`vitest run src/app/user`),
`--filter` is `-t`, and `--reporters` with `--output-file` are `--reporter=junit --outputFile=junit.xml`.
Snapshots that `ng test` wrote stay valid.

### `providersFile`

```typescript
import { NgModule } from '@angular/core'
import { getTestBed } from '@angular/core/testing'
import { BrowserTestingModule, platformBrowserTesting } from '@angular/platform-browser/testing'

import providers from './test-providers'

@NgModule({ providers })
class TestProviders {}

getTestBed().initTestEnvironment([BrowserTestingModule, TestProviders], platformBrowserTesting(), {
  errorOnUnknownElements: true,
  errorOnUnknownProperties: true,
})
```

## zone.js

`fakeAsync` and `waitForAsync` need three imports at the start of `src/test-setup.ts`, in this order:

```typescript
import 'zone.js'
import 'zone.js/testing'
import 'zone.js/plugins/vitest-patch'
```

- The patch came with zone.js 0.16.2. For Angular 20, which has 0.15, install a second one only for it,
  `npm i -D zone.js-vitest@npm:zone.js@^0.16.4`, and import `zone.js-vitest/plugins/vitest-patch`.
- It patches the global functions, and not `import { it } from 'vitest'`.
- Do not set `zoneless: true` in the plugin while tests use `fakeAsync`.

## Tests in a browser

jsdom has no layout: `getBoundingClientRect()` is 0 and `innerText` is undefined. For the tests that need it:

```bash
npm i -D @vitest/browser-playwright@^5 playwright
```

`vitest.browser.config.mts`, for `vitest run -c vitest.browser.config.mts`:

```typescript
import { playwright } from '@vitest/browser-playwright'
import { mergeConfig } from 'vitest/config'

import base from './vite.config.mts'

export default mergeConfig(base({ mode: 'test', command: 'serve' }), {
  test: {
    browser: {
      enabled: true,
      headless: true,
      provider: playwright(),
      instances: [{ browser: 'chromium' }],
    },
  },
})
```

If `vite.config.mts` exports an object and not a function, it is `mergeConfig(base, …)`. The CLI puts the
global styles into the page. Here, import them in the setup file: `import './styles.scss'`.

## Karma and Jasmine

Karma has no equivalent. There are two ways, and the user decides:

- **Later.** `dev` and `build` go to Vite, and `ng test` stays with Karma, `angular.json` and
  `@angular/build` or `@angular-devkit/build-angular`. Do not install Vitest then. This was tried with
  Angular 20, and it is the right first step for a big project.
- **Now.** Move the specs to Vitest, as follows.

1. Look for tests with a callback, `it('…', (done) => { … })`. **Rewrite them before step 2**, with
   `async`/`await` or as `it('…', () => new Promise<void>((done) => { … }))`. The schematic makes them
   `async`, and drops the `done()`: a wrong assertion in a timer then passes, without a word.
2. Run the schematic of the CLI. With Angular 21 and 22:

   ```bash
   npx ng generate @schematics/angular:refactor-jasmine-vitest --project=<name> --verbose
   ```

   Angular 20 does not have it, but can use that of 22:

   ```bash
   npm i -D schematics-22@npm:@schematics/angular@22
   npx ng generate schematics-22:refactor-jasmine-vitest --project=<name> --verbose
   npm uninstall schematics-22
   ```

3. Search its result for `TODO`, `withArgs` and `jasmine.`: these are for you. Format it.
4. Install Vitest, and remove the old packages that are there in the same step. This needs the user's yes, as
   `ng test` and `ng build` end with it. In older projects it is `@angular-devkit/build-angular`:

   ```bash
   npm uninstall @angular/build karma karma-chrome-launcher karma-coverage karma-jasmine karma-jasmine-html-reporter jasmine-core @types/jasmine
   npm i -D vitest@^5 vite@^8 jsdom sass@^1
   ```

   Next to `@angular/build` 20, `npm i -D vitest` gives Vitest 3 with a Vite of its own, which does not
   work with the plugin.

5. Follow step 8 of the skill, with `restoreMocks: true` in `test`: Jasmine restores spies after each test,
   Vitest does not. In `tsconfig.spec.json`, `"types": ["vitest/globals"]` takes the place of `"jasmine"`.
6. `npx oxc-ngc -p tsconfig.spec.json` finds what the schematic left wrong, such as
   `mockReturnValue(undefined)` or `toThrowError(TypeError, 'text')`.
7. Compare the number of tests with the last run of `ng test`, name by name if it is not the same. Then ask
   whether `karma.conf.js` and the target `test` can go.

## `@analogjs/vite-plugin-angular`

`import angular from '@analogjs/vite-plugin-angular'` becomes `import { angular } from '@oxc-angular/vite'`.

- `tsconfig`, `workspaceRoot`, `inlineStylesExtension`, `jit`, `liveReload` and `fileReplacements` have the
  same names. Set `tsconfig`: Analog looks for `tsconfig.app.json` by itself, this plugin for
  `tsconfig.json`.
- `disableTypeChecking: false` is `typeCheck: true`.
- Leave `jit` out. Analog has it on in tests, but overrides of `TestBed` and ng-mocks work without it.
- `setupTestBed()` of `@analogjs/vitest-angular` is the setup file of step 8. It has both `errorOnUnknown…`
  options off, so some tests can fail now, and show wrong templates.
- Snapshots change: the root element is the host, and there are `_ngcontent-…` attributes. If the user wants
  to keep the old ones, the setup files of Analog also work with this plugin.

## End-to-end and component tests

There is no `ng e2e` any more. Playwright starts Vite itself:

```typescript
use: { baseURL: 'http://localhost:4200' },
webServer: {
  command: process.env.CI
    ? 'npx vite build && npx vite preview --port 4200 --strictPort'
    : 'npx vite --port 4200 --strictPort',
  url: 'http://localhost:4200',
  reuseExistingServer: !process.env.CI,
},
```

Cypress was not tried. Its component tests for Angular are for webpack only, says its documentation: keep the
packages of the CLI for them, or write them for Vitest in a browser.

## Symptoms

| Symptom                                                                                                                       | Cause and fix                                                                                                                        |
| ----------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| A test passes or fails as before an edit of a template                                                                        | The cache of Vitest 5: `fsModuleCache: false`. `npx vitest --clearCache` empties it. Vitest 4 has it off, leave the option out there |
| `zone-testing.js is needed for the fakeAsync() test helper`, or `Expected to be running in 'ProxyZone', but it was not found` | One of the three imports of [zone.js](#zonejs) is missing                                                                            |
| `Failed to resolve import "@oxc-project/runtime/helpers/asyncToGenerator"`                                                    | There is an old Vitest with its own Vite. `npm ls vite`                                                                              |
| `Cannot read properties of null (reading 'edgesOut')` in `npm i`                                                              | npm 10 with Vitest 4.1: `npx npm@11 install`, or Vitest 5                                                                            |
| Errors about `src/test-setup.ts` in dev or in a build                                                                         | It is not in `exclude` of `tsconfig.app.json`. For `import './styles.scss'`, add `"vite/client"` to `types` in `tsconfig.spec.json`  |
| `ERR_UNSUPPORTED_DIR_IMPORT` in a library, or `fakeAsync` does not wait for its code                                          | Vitest leaves `node_modules` to Node.js: `test: { server: { deps: { inline: ['the-library'] } } }`                                   |
| `Failed to parse URL from /x`                                                                                                 | A `fetch` in jsdom. `ng test` has that, too: `HttpTestingController`                                                                 |
| A `waitForAsync` test passes, though it prints a failed assertion                                                             | `fixture.whenStable().then(…)` ends too late for Vitest, also in `ng test`: `await fixture.whenStable()`                             |
