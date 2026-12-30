# Tests

Vitest runs the specs with the same `vite.config.mts`. The results were those of `ng test` for a project without
zone.js, one with it, and one that came from Karma and Jasmine.

- [What `ng test` does by itself](#what-ng-test-does-by-itself), [options](#options-of-the-builder-unit-test)
- [zone.js](#zonejs), [tests in a browser](#tests-in-a-browser)
- [Karma and Jasmine](#karma-and-jasmine), [Analog](#analogjsvite-plugin-angular),
  [end-to-end and component tests](#end-to-end-and-component-tests)
- [Symptoms](#symptoms)

## What `ng test` does by itself

The builder `@angular/build:unit-test` starts Vitest, too, and sets it up. Without it, the config and the setup file
of step 8 do that:

<!-- prettier-ignore -->
| `ng test` | With Vitest directly |
| --- | --- |
| calls `initTestEnvironment` | `src/test-setup.ts`. Without `errorOnUnknownElements` and `errorOnUnknownProperties` a wrong template is only a message in the console, and the test passes |
| `globals` | `globals: true`, and `"types": ["vitest/globals"]` in `tsconfig.spec.json`. Angular destroys the components after a test only with it |
| jsdom, or happy-dom if it is installed | `environment: 'jsdom'`. Vitest's own default is `node` |
| takes the specs below `sourceRoot` | `include: ['src/**/*.{spec,test}.ts']`. Without it, Vitest also takes `e2e/*.spec.ts` of Playwright |
| checks the types of the specs and their templates | `oxc-ngc -p tsconfig.spec.json`. `typeCheck` of the plugin does nothing in Vitest |
| `define`, `fileReplacements`, styles of `buildTarget` (`development`) | The same options in `vite.config.mts`. The mode is `test`, so do not tie the files of `development` to `mode === 'development'` |
| `isolate: false` | Vitest's default is `true`. The results are the same, only slower |

## Options of the builder `unit-test`

<!-- prettier-ignore -->
| `angular.json` | `test` in `vite.config.mts` |
| --- | --- |
| `setupFiles` | `setupFiles: ['src/test-setup.ts', …yours]` and `sequence: { setupFiles: 'list' }`: the CLI runs them in order, Vitest at the same time |
| `polyfills` | Import them first in `src/test-setup.ts` |
| `providersFile` | [Below](#providersfile) |
| `coverage`, `coverageReporters`, `coverageInclude`, `coverageExclude` | `npm i -D @vitest/coverage-v8`, `vitest run --coverage`, `coverage: { reporter: […], include: […], exclude: ['src/zone-vitest-patch.js', …], reportsDirectory: 'coverage/<project>' }`. The numbers differ, as v8 also counts templates: in one project 81 % of the functions and not 93 %. So a threshold may have to change |
| `browsers` | [Tests in a browser](#tests-in-a-browser) |
| `runnerConfig` with a `vitest-base.config.ts` | Move its content to `test`. Not tried |

`ng test --watch=false` is `vitest run`, `--include` is a part of the path (`vitest run src/app/user`), `--filter` is
`-t`, and `--reporters` with `--output-file` are `--reporter=junit --outputFile=junit.xml`. Snapshots that `ng test`
wrote stay valid.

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

- The patch came with zone.js 0.16.2. Angular 19 and 20 have 0.15, so take that one file from a newer version, and
  import it as `'./zone-vitest-patch.js'`:

  ```bash
  npm pack zone.js@0.16
  tar -xzf zone.js-0.16.*.tgz package/fesm2015/vitest-patch.js
  mv package/fesm2015/vitest-patch.js src/zone-vitest-patch.js
  rm -r package zone.js-0.16.*.tgz
  ```

  Do not install a second zone.js under another name: `ng update` fails with it.

- It patches the global functions, and not `import { it } from 'vitest'`.
- Do not set `zoneless: true` in the plugin while tests use `fakeAsync`.

## Tests in a browser

jsdom has no layout: `getBoundingClientRect()` is 0 and `innerText` is undefined. For the tests that need it, with the
major version of your `vitest`:

```bash
npm i -D @vitest/browser-playwright@^5 playwright
```

`vitest.browser.config.mts`, for `vitest run -c vitest.browser.config.mts`:

```typescript
import { playwright } from '@vitest/browser-playwright'
import { mergeConfig } from 'vitest/config'

import base from './vite.config.mjs'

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

The import ends in `.mjs` for TypeScript, and finds `vite.config.mts`. If that file exports an object and not a
function, it is `mergeConfig(base, …)`. The CLI puts the global styles into the page. Here, import them in the setup
file: `import './styles.scss'`.

## Karma and Jasmine

Karma has no equivalent. There are two ways, and the user decides:

- **Later.** `dev` and `build` go to Vite, and `ng test` stays with Karma, `angular.json` and `@angular/build` or
  `@angular-devkit/build-angular`. Do not install Vitest then. This was tried with Angular 20, and it is the right
  first step for a big project.
- **Now.** Move the specs to Vitest, as follows. From point 4 on `ng test` does not work any more, and without
  `@angular/build` no `ng build`. So first prove `vite` and `vite build` (step 10), and ask. In a workspace, Karma can
  go after the last project.

1. Look for tests with a callback, `it('…', (done) => { … })`. **Rewrite them before point 2**, with `async`/`await`
   or as `it('…', () => new Promise<void>((done) => { … }))`. The schematic makes them `async`, and drops the
   `done()`: a wrong assertion in a timer then passes, without a word.
2. Run the schematic of the CLI. With Angular 21 and 22:

   ```bash
   npx ng generate @schematics/angular:refactor-jasmine-vitest --project=<name> --verbose
   ```

   Angular 19 and 20 do not have it, but can use that of 22:

   ```bash
   npm i -D schematics-22@npm:@schematics/angular@22
   npx ng generate schematics-22:refactor-jasmine-vitest --project=<name> --verbose
   npm uninstall schematics-22
   ```

3. Delete its report `jasmine-vitest-<date>.md`. Format the changed specs, as it indents them with 4 spaces: with the
   formatter of the project, or `npx prettier@3 --print-width <that of the code> --write <the specs>`. Search them for
   `TODO`, `withArgs` and `jasmine.`: these are for you.
4. Install Vitest, and remove the old packages that are there. In older projects it is
   `@angular-devkit/build-angular`.

   ```bash
   npm uninstall @angular/build karma karma-chrome-launcher karma-coverage karma-jasmine karma-jasmine-html-reporter jasmine-core @types/jasmine
   npm i -D vitest@^5 vite@^8 jsdom sass-embedded@^1
   ```

   If `@angular/build` has to stay, because a library is built with it, take `vitest@^4.1`: with 5, `ng update` to
   Angular 21 stops (`incompatible peer dependency to "vitest"`). npm needs the `.npmrc` of step 4 of the skill then. Or
   build the library [without the CLI](workspaces.md#how-to-build-a-library).

5. Follow step 8 of the skill, and besides:
   - `restoreMocks: true` in `test`. Jasmine restores spies after each test, Vitest does not.
   - In `tsconfig.spec.json`, `"types": ["vitest/globals"]` takes the place of `"jasmine"`, and `src/main.ts` belongs
     into `include`. Without it, a component that an NgModule declares gives NG8001 and NG8004.
   - If `tsconfig.json` has no `files`, an editor uses it for the specs and does not know `describe`. Add what
     `ng new` writes today:
     `"files": [], "references": [{ "path": "./tsconfig.app.json" }, { "path": "./tsconfig.spec.json" }]`.
   - If the target `test` has `scripts`, load them in `src/test-setup.ts`, with `"vite/client"` in the `types` of
     `tsconfig.spec.json`:

     ```typescript
     import jquery from '../node_modules/jquery/dist/jquery.min.js?raw'

     // A classic script, whose variables are global
     ;(0, eval)(jquery)
     ```

6. `npx oxc-ngc -p tsconfig.spec.json` finds what the schematic left wrong. Often this is an object of `vi.fn()` from
   `createSpyObj`, which is no `MockedObject<OrderService>` (TS2322): write
   `} as unknown as MockedObject<OrderService>`. Others are `mock.lastCall[0]` (TS2532 or TS18048, `mock.lastCall![0]`),
   `mockReturnValue(undefined)` and `toThrowError(TypeError, 'text')`.

   NG8001, NG8002 or NG8004 for a component that only `TestBed` declares: Karma did not check the templates of specs.
   Make it standalone with the `imports` that it needs, and put it into the `imports` of `TestBed`. If there are many,
   `tsc -p tsconfig.spec.json --noEmit` in the script `test` checks what Karma did.

7. Compare the number of tests with the last run of `ng test`, name by name if it is not the same. Then ask whether
   `karma.conf.js` and the target `test` can go.

## `@analogjs/vite-plugin-angular`

Tests with it can stay: they do not depend on the build, but need `@angular/build`. To change them is a step of its
own, which the user decides. In a big app, 98 % of the specs passed without a change, and the others had to be edited.

`import angular from '@analogjs/vite-plugin-angular'` becomes `import { angular } from '@oxc-angular/vite'`.

- `tsconfig`, `workspaceRoot`, `inlineStylesExtension`, `jit`, `liveReload` and `fileReplacements` have the same
  names. Set `tsconfig`: Analog looks for `tsconfig.app.json` by itself, this plugin for `tsconfig.json`.
- `disableTypeChecking: false` is `typeCheck: true`.
- Leave `jit` out. Analog has it on in tests, but overrides of `TestBed` and ng-mocks work without it. Only
  `MockComponent()` of a component with `@defer` needs `jit: true`: without it, ng-mocks finds no "Angular
  decorators".
- Specs that passed because Analog left the component styles empty, or did not put a mock into a standalone component,
  can fail. The output of Angular's own compiler gives the same result there: change the spec.
- `setupTestBed()` of `@analogjs/vitest-angular` is the setup file of step 8. It has both `errorOnUnknown…` options
  off, so some tests can fail now, and show wrong templates.
- Snapshots change: the root element is the host, and there are `_ngcontent-…` attributes. If the user wants to keep
  the old ones, the setup files of Analog also work with this plugin.

## End-to-end and component tests

There is no `ng e2e` any more. Playwright starts Vite itself:

```typescript
use: { baseURL: 'http://localhost:4200' },
webServer: {
  command: process.env['CI']
    ? 'npx vite build && npx vite preview --port 4200 --strictPort'
    : 'npx vite --port 4200 --strictPort',
  url: 'http://localhost:4200',
  reuseExistingServer: !process.env['CI'],
},
```

Cypress was not tried. Its component tests for Angular are for webpack only, says its documentation: keep the packages
of the CLI for them, or write them for Vitest in a browser.

## Symptoms

<!-- prettier-ignore -->
| Symptom | Cause and fix |
| --- | --- |
| NG8001 or NG8004 from `oxc-ngc -p tsconfig.spec.json`, though the app has no error | The NgModule that declares the component is not in the program: `src/main.ts` in `include`. For a component of a spec, see point 6 [above](#karma-and-jasmine) |
| `zone-testing.js is needed for the fakeAsync() test helper`, or `Expected to be running in 'ProxyZone', but it was not found` | One of the three imports of [zone.js](#zonejs) is missing |
| `Failed to resolve import "@oxc-project/runtime/helpers/asyncToGenerator"` | There is an old Vitest with its own Vite. `npm ls vite` |
| `Cannot read properties of null (reading 'edgesOut')` in `npm i` | npm 10 with Vitest 4.1: `npx npm@11 install`, or Vitest 5 |
| Errors about `src/test-setup.ts` in dev or in a build | It is not in `exclude` of `tsconfig.app.json`. For `import './styles.scss'`, add `"vite/client"` to `types` in `tsconfig.spec.json` |
| `ERR_UNSUPPORTED_DIR_IMPORT` in a library, or `fakeAsync` does not wait for its code | Vitest leaves `node_modules` to Node.js: `test: { server: { deps: { inline: ['the-library'] } } }` |
| `Failed to parse URL from /x` | A `fetch` in jsdom. `ng test` has that, too: `HttpTestingController` |
| A `waitForAsync` test passes, though it prints a failed assertion | `fixture.whenStable().then(…)` ends too late for Vitest, also in `ng test`: `await fixture.whenStable()` |
