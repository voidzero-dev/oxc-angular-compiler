# Workspaces and libraries

For an `angular.json` with several projects. This was tried with a workspace of Angular 22 and one of Angular 20, each
with two apps and two libraries, and the apps were the same in a browser.

- [Applications](#applications), [tests](#tests), [libraries used by an app](#libraries-used-by-an-app)
- [How to build a library](#how-to-build-a-library), [tsdown](#tsdown)
- [angular.json stays](#angularjson-stays), [Storybook](#storybook), [Nx](#nx)
- [Symptoms](#symptoms)

Move one app at a time, and leave the libraries for last, or as they are.

## Applications

Each app gets a config next to its new `index.html`, the copy in `projects/store/` of that in `projects/store/src/`.
What they share is in a function, `vite.app.mts` in the root of the workspace:

```typescript
import { join } from 'node:path'

import { angular, type PluginOptions } from '@oxc-angular/vite'
import { defineConfig } from 'vitest/config'

const workspaceRoot = import.meta.dirname

/** The Vite config of the application in projects/<name>. */
export function app(
  name: string,
  port: number,
  options: PluginOptions = {},
  setupFile = 'test-setup.ts',
) {
  const project = join(workspaceRoot, 'projects', name)
  return defineConfig({
    root: project,
    cacheDir: join(workspaceRoot, 'node_modules/.vite', name),
    resolve: {
      // Vitest reads no `module` field, which is all that the secondary entry points of ng-packagr have
      mainFields: process.env['VITEST'] ? ['module'] : undefined,
    },
    plugins: [
      angular({
        workspaceRoot,
        tsconfig: join(project, 'tsconfig.app.json'),
        typeCheck: true,
        ...options,
      }),
    ],
    server: { port },
    build: { outDir: join(workspaceRoot, 'dist', name, 'browser'), emptyOutDir: true },
    test: {
      name,
      globals: true,
      environment: 'jsdom',
      include: ['src/**/*.{spec,test}.ts'],
      setupFiles: [join(workspaceRoot, setupFile)],
    },
  })
}
```

`projects/admin/vite.config.mts`:

```typescript
import { app } from '../../vite.app.mjs'

export default app('admin', 4201)
```

`projects/store/vite.config.mts`, for an app with options of its own:

```typescript
import { defineConfig, mergeConfig } from 'vitest/config'

import { app } from '../../vite.app.mjs'

export default defineConfig(({ mode }) =>
  mergeConfig(app('store', 4200, { inlineStylesExtension: 'scss' }, 'test-setup.zone.ts'), {
    define: { APP_VERSION: "'1.4.0'" },
    build: { sourcemap: mode === 'development' },
  }),
)
```

The import ends in `.mjs`, the name that TypeScript wants for a `.mts` file. The paths are absolute because `tsconfig`
is relative to the folder in which you start Vite, and `--outDir` to the folder of the app. From the root of the
workspace:

| CLI              | Vite                         |
| ---------------- | ---------------------------- |
| `ng serve store` | `vite projects/store`        |
| `ng build store` | `vite build projects/store`  |
| `ng test store`  | `vitest run --project store` |
| `ng test`        | `vitest run`                 |

## Tests

`test-setup.ts` in the root is the setup file of step 8. Projects with zone.js, or with a `providersFile`, need one of
their own. Put it into `include` of their `tsconfig.spec.json`: `"../../test-setup.ts"`. `vitest.config.mts` in the root
finds the projects:

```typescript
import { defineConfig } from 'vitest/config'

export default defineConfig({
  test: { projects: ['projects/*/{vite,vitest}.config.mts'] },
})
```

A library has a `vitest.config.mts` of its own:

```typescript
import { join } from 'node:path'

import { angular } from '@oxc-angular/vite'
import { defineConfig } from 'vitest/config'

const project = import.meta.dirname
const workspaceRoot = join(project, '../..')

export default defineConfig({
  root: project,
  // `mainFields` as above, for a library that uses another one
  resolve: { mainFields: ['module'] },
  plugins: [
    angular({
      workspaceRoot,
      tsconfig: join(project, 'tsconfig.spec.json'),
    }),
  ],
  test: {
    name: 'ui',
    globals: true,
    environment: 'jsdom',
    setupFiles: [join(workspaceRoot, 'test-setup.ts')],
  },
})
```

The script `test` checks the types of each project, and then runs all tests:
`oxc-ngc -p projects/ui/tsconfig.spec.json && oxc-ngc -p projects/store/tsconfig.spec.json && vitest run`.

## Libraries used by an app

- **From `dist/`**, as `paths` in the root `tsconfig.json` say after `ng generate library`: leave them. Build the library
  first, as for `ng serve`. With
  `ng build kit --watch --configuration development` next to Vite, the page reloads after each build.
- **From the sources**, for hot updates of a library: put `paths` to them into `tsconfig.app.json` and
  `tsconfig.spec.json` of the app, and not into the root `tsconfig.json`, which would break the build of libraries that
  import others.

  ```json
  "paths": {
    "ui": ["../ui/src/public-api.ts"],
    "@acme/kit": ["../kit/src/public-api.ts"],
    "@acme/kit/charts": ["../kit/charts/public-api.ts"],
    "@acme/kit/theme": ["../kit/theme/_index.scss"]
  }
  ```

  `styleIncludePaths` of the library become `css.preprocessorOptions.scss.loadPaths` in the config of the app, as
  absolute paths.

- **A package that is linked** into `node_modules` needs nothing.

## How to build a library

All three ways work with apps on Vite:

- **Leave it.** `ng build kit` still works with `@angular/cli`, `@angular/build` and `angular.json`, for the builder
  `:ng-packagr` and for `:library`, which `ng generate library` writes since 22.3. Best if the library is published.
- **ng-packagr without the CLI.** The output is the same, but npm marks the package as deprecated:
  `ng-packagr -p projects/kit/ng-package.json -c projects/kit/tsconfig.lib.prod.json`
- **tsdown.** Only if the user wants to get rid of ng-packagr or `@angular/build`.

## tsdown

`npm i -D tsdown`. This is `projects/kit/tsdown.config.mts` for a library with a secondary entry point `charts`,
`styleIncludePaths` and assets. `compilationMode: 'partial'` is what a published library needs.

```typescript
import { join } from 'node:path'

import { angular } from '@oxc-angular/vite'
import { defineConfig } from 'tsdown'

// `styleIncludePaths` of ng-package.json: Sass reads this, as there are no `css` options without Vite
process.env.SASS_PATH = join(import.meta.dirname, 'styles')

export default defineConfig({
  // dist/kit/index.js and dist/kit/charts/index.js, the `exports` of package.json
  entry: {
    index: 'src/public-api.ts',
    'charts/index': 'charts/public-api.ts',
  },
  tsconfig: 'tsconfig.lib.json',
  platform: 'neutral',
  outDir: '../../dist/kit',
  // As with ng-packagr, neither the other entry points nor Angular and RxJS are bundled
  deps: { neverBundle: [/^@acme\/kit(\/|$)/, /^@angular\//, /^rxjs(\/|$)/] },
  dts: true,
  sourcemap: true,
  copy: ['package.json', 'README.md', 'CHANGELOG.md', 'theme'],
  plugins: [
    angular({
      compilationMode: 'partial',
      inlineStylesExtension: 'scss',
      typeCheck: true,
    }),
  ],
})
```

ng-packagr writes `exports` and finds the entry points by itself. Here you do that:

1. In `projects/kit/package.json`, which is copied as it is:

   ```json
   "type": "module",
   "exports": {
     ".": { "types": "./index.d.ts", "default": "./index.js" },
     "./charts": { "types": "./charts/index.d.ts", "default": "./charts/index.js" },
     "./theme": { "sass": "./theme/_index.scss" },
     "./package.json": "./package.json"
   },
   "sideEffects": false
   ```

   With `"type": "module"`, tsdown writes `index.js` and `index.d.ts`, and `paths` to `./dist/kit` still find them.
   Without it they are `index.mjs` and `index.d.mts`, and the app says `TS2307 Cannot find module`.

2. In the same file, name each package that the library imports in `peerDependencies` or `dependencies`.
   `ng generate library` only names `@angular/core` and `@angular/common`, and tsdown bundles what is missing, which it
   tells with `Detected dependencies in bundle`. With a second `@angular/router` or `@angular/forms`, an app fails
   with NG0201.

3. In `tsconfig.lib.json`, `paths` for all entry points of the library:

   ```json
   "paths": {
     "@acme/kit": ["./src/public-api.ts"],
     "@acme/kit/charts": ["./charts/public-api.ts"]
   }
   ```

Build it with `tsdown --config projects/kit/tsdown.config.mts`, and next to a dev server with `--watch --no-clean`.
Compare the `.d.ts` files with those of the old build. Their text differs, but the exported names and the selectors,
inputs and outputs in `ɵɵComponentDeclaration` have to be the same. Compare `exports` with the
`package.json` that ng-packagr wrote, and try the new `dist/kit` in an app before the user publishes it.

A component that is declared by an NgModule in another file gets its scope at run time, and keeps all that the module
imports. Apps get bigger by it. The README has more in "Library builds".

## angular.json stays

Keep the file **with the targets `build` and `serve`**, even if `@angular/build` is gone at the end. `ng generate`,
`ng add` and `ng lint` work with `@angular/cli` alone. `ng update` reads the targets: without them it fails, or skips
changes of the tsconfig without a word.

If a schematic such as `ng add @angular/material` has to edit `index.html`, set `architect.build.options.index` to
`projects/store/index.html`. `ng build` of that app does not work with this file.

`npm uninstall @angular/build` only when no library, `ng test`, `ng extract-i18n` or Storybook uses it.

## Storybook

`@storybook/angular-vite` needs `@angular/cli`, `@angular/build`, `@analogjs/vite-plugin-angular` and the build target
that `browserTarget` names. Keep them all; the app can still move. Storybook reads the Vite config of the app too, and
works with both plugins in it. `@storybook/angular`, for webpack, was not tried.

## Nx

Nx itself was not tried, only its layout with Vite. **Tell the user that before you start.** The config for
`apps/shop/vite.config.mts` is that of an app above, with `root: import.meta.dirname`,
`cacheDir: '../../node_modules/.vite/apps/shop'`, `build.outDir: '../../dist/apps/shop/browser'`, and
`workspaceRoot: join(import.meta.dirname, '../..')`. According to its source, the plugin `@nx/vite` makes the targets
`build` and `serve` from this file, if `project.json` has none of the same name.

## Symptoms

<!-- prettier-ignore -->
| Symptom | Cause and fix |
| --- | --- |
| `Failed to resolve import "@acme/kit"`, or Sass: `Can't find stylesheet to import` | `paths` are not read: `angular()` in that config has no `tsconfig`, or an entry of `paths` ends in `.d.ts`. Write it without the extension |
| `Failed to resolve import "@acme/kit/charts"`, only in Vitest | `mainFields`, see the function above |
| `Tsconfig not found` | `tsconfig` has to be an absolute path |
| tsdown: `TS2307 Cannot find module '@acme/kit'`, or `Could not read what '…' in '@Component.imports'` | `paths` in `tsconfig.lib.json` are missing, see above |
| tsdown: `Can't find stylesheet to import` | `SASS_PATH`, see above |
| The dev server shows an empty page while a library is built | `tsdown --watch` without `--no-clean` |
| `eslint.config.js` fails | Somebody added `"type": "module"` to the root `package.json`. Take it out, and name configs `.mts` |
| Storybook: `Cannot find module '@angular/build/package.json'` | Keep `@angular/build` |
| `ng update` ends with `ELSPROBLEMS` | `@angular/build` was deleted by hand: `npm uninstall @angular/build` |
