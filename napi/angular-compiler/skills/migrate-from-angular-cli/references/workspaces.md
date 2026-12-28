# Workspaces and libraries

For an `angular.json` with several projects. This was tried with a workspace of Angular 22 that has two apps
and two libraries, and both apps were the same in a browser.

- [Applications](#applications), [tests](#tests), [libraries used by an app](#libraries-used-by-an-app)
- [How to build a library](#how-to-build-a-library), [tsdown](#tsdown)
- [angular.json stays](#angularjson-stays), [Storybook](#storybook), [Nx](#nx)
- [Symptoms](#symptoms)

Move one app at a time, and leave the libraries for last, or as they are.

## Applications

Each app gets a config next to its `index.html`, which moves from `projects/store/src/` to `projects/store/`.
What they share is in a function, `vite.app.mts` in the root of the workspace:

```typescript
import { join } from 'node:path'

import { angular, type PluginOptions } from '@oxc-angular/vite'
import { defineConfig } from 'vitest/config'

const workspaceRoot = import.meta.dirname

/** The Vite config of the application in projects/<name>. */
export function app(name: string, port: number, options: PluginOptions = {}) {
  const project = join(workspaceRoot, 'projects', name)
  return defineConfig({
    root: project,
    cacheDir: join(workspaceRoot, 'node_modules/.vite', name),
    resolve: {
      tsconfigPaths: true,
      // Vitest reads no `module` field, which is all that the secondary entry points of ng-packagr have
      mainFields: process.env.VITEST ? ['module'] : undefined,
    },
    plugins: [
      angular({
        workspaceRoot,
        tsconfig: join(project, 'tsconfig.app.json'),
        strictInjectionParameters: true,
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
      setupFiles: [join(workspaceRoot, 'test-setup.ts')],
      fsModuleCache: false,
    },
  })
}
```

`projects/admin/vite.config.mts`:

```typescript
import { app } from '../../vite.app.mts'

export default app('admin', 4201)
```

The paths are absolute because `tsconfig` is relative to the folder in which you start Vite, and `--outDir` to
the folder of the app. From the root of the workspace:

| CLI              | Vite                         |
| ---------------- | ---------------------------- |
| `ng serve store` | `vite projects/store`        |
| `ng build store` | `vite build projects/store`  |
| `ng test store`  | `vitest run --project store` |
| `ng test`        | `vitest run`                 |

## Tests

`test-setup.ts` in the root is the setup file of step 8, and `vitest.config.mts` in the root finds the projects:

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
  resolve: { tsconfigPaths: true },
  plugins: [
    angular({
      workspaceRoot,
      tsconfig: join(project, 'tsconfig.spec.json'),
      strictInjectionParameters: true,
    }),
  ],
  test: {
    name: 'ui',
    globals: true,
    environment: 'jsdom',
    setupFiles: [join(workspaceRoot, 'test-setup.ts')],
    fsModuleCache: false,
  },
})
```

`fsModuleCache` has to be in each project. In the root config it does nothing for them.

## Libraries used by an app

- **From `dist/`**, as `paths` in the root `tsconfig.json` say after `ng generate library`: leave them, with
  `resolve.tsconfigPaths: true`. Build the library first, as for `ng serve`. With
  `ng build kit --watch --configuration development` next to Vite, the page reloads after each build. That
  configuration does not build in partial mode: **build the library again for production before `vite build`**. If
  not, components that the app gets through an NgModule of the library are missing, without an error.
- **From the sources**, for hot updates of a library: put `paths` to them into `tsconfig.app.json` of the app,
  and not into the root `tsconfig.json`, which would break the build of libraries that import others.

  ```json
  "paths": {
    "ui": ["../ui/src/public-api.ts"],
    "@acme/kit": ["../kit/src/public-api.ts"],
    "@acme/kit/charts": ["../kit/charts/public-api.ts"],
    "@acme/kit/theme": ["../kit/theme/_index.scss"]
  }
  ```

  `styleIncludePaths` of the library become `css.preprocessorOptions.scss.loadPaths` in the config of the app,
  as absolute paths.

- **A package that is linked** into `node_modules` needs nothing.

## How to build a library

All three ways work with apps on Vite:

- **Leave it.** `ng build kit` still works with `@angular/cli`, `@angular/build` and `angular.json`. Best if the
  library is published.
- **ng-packagr without the CLI.** The output is the same:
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
  // An entry point imports the others by name, as with ng-packagr
  deps: { neverBundle: [/^@acme\/kit(\/|$)/] },
  dts: true,
  sourcemap: true,
  copy: ['package.json', 'README.md', 'CHANGELOG.md', 'theme'],
  plugins: [
    angular({
      compilationMode: 'partial',
      inlineStylesExtension: 'scss',
      strictInjectionParameters: true,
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

   With `"type": "module"`, tsdown writes `index.js` and `index.d.ts`, and `paths` to `./dist/kit` still find
   them. Without it they are `index.mjs` and `index.d.mts`, and the app says `TS2307 Cannot find module`.

2. In `tsconfig.lib.json`, `paths` for all entry points of the library:

   ```json
   "paths": {
     "@acme/kit": ["./src/public-api.ts"],
     "@acme/kit/charts": ["./charts/public-api.ts"]
   }
   ```

Build it with `tsdown --config projects/kit/tsdown.config.mts`, and next to a dev server with
`--watch --no-clean`. Compare the `.d.ts` files with those of the old build: they have to be the same. Compare
`exports` with the `package.json` that ng-packagr wrote, and try the new `dist/kit` in an app before the user
publishes it.

A component that is declared by an NgModule in another file gets its scope at run time, and keeps all that the
module imports. Apps get bigger by it. The README has more in "Library builds".

## angular.json stays

Keep the file **with its targets**, even if `@angular/build` is gone at the end. `ng generate`, `ng add` and
`ng lint` work with `@angular/cli` alone. `ng update` reads the targets: without them it fails, or skips changes
of the tsconfig without a word.

If a schematic such as `ng add @angular/material` has to edit `index.html`, set
`architect.build.options.index` to `projects/store/index.html`. `ng build` of that app does not work with this file.

`npm uninstall @angular/build` only when no library, `ng test`, `ng extract-i18n` or Storybook uses it.

## Storybook

`@storybook/angular-vite` needs `@angular/cli`, `@angular/build`, `@analogjs/vite-plugin-angular` and the build
target that `browserTarget` names. Keep them all; the app can still move. Storybook reads the Vite config of the
app too, and works with both plugins in it. `@storybook/angular`, for webpack, was not tried.

## Nx

Nx itself was not tried, only its layout with Vite. **Tell the user that before you start.** The config for
`apps/shop/vite.config.mts` is that of an app above, with `root: import.meta.dirname`,
`cacheDir: '../../node_modules/.vite/apps/shop'`, `build.outDir: '../../dist/apps/shop/browser'`, and
`workspaceRoot: join(import.meta.dirname, '../..')`. According to its source, the plugin `@nx/vite` makes the targets
`build` and `serve` from this file, if `project.json` has none of the same name.

## Symptoms

| Symptom                                                                                               | Cause and fix                                                                                      |
| ----------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| `Failed to resolve import "@acme/kit"`, or Sass: `Can't find stylesheet to import`                    | `paths` are not read: `resolve: { tsconfigPaths: true }`                                           |
| `Failed to resolve import "@acme/kit/charts"`, only in Vitest                                         | `mainFields`, see the function above                                                               |
| `Tsconfig not found`                                                                                  | `tsconfig` has to be an absolute path                                                              |
| tsdown: `TS2307 Cannot find module '@acme/kit'`, or `Could not read what '…' in '@Component.imports'` | `paths` in `tsconfig.lib.json` are missing, see above                                              |
| tsdown: `Can't find stylesheet to import`                                                             | `SASS_PATH`, see above                                                                             |
| The dev server shows an empty page while a library is built                                           | `tsdown --watch` without `--no-clean`                                                              |
| `eslint.config.js` fails                                                                              | Somebody added `"type": "module"` to the root `package.json`. Take it out, and name configs `.mts` |
| Storybook: `Cannot find module '@angular/build/package.json'`                                         | Keep `@angular/build`                                                                              |
| `ng update` ends with `ELSPROBLEMS`                                                                   | `@angular/build` was deleted by hand: `npm uninstall @angular/build`                               |
