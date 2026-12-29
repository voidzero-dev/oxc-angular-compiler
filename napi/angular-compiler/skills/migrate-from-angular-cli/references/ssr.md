# SSR and prerendering

Vite builds the client and the server with one command, prerenders the pages, and its dev server renders pages with
`src/server.ts`. In a comparison with Angular 22, all pages had the status, headers and HTML of the CLI's server, and
hydration did the same. More about each part is in the
[README of the package](https://github.com/voidzero-dev/oxc-angular-compiler/blob/main/napi/angular-compiler/README.md#server-environments-ssr).

## Config

This comes on top of the config of step 7 (`resolve`, `fileReplacements`, `test`, …). It is for
`"server": "src/main.server.ts"`, `"ssr": { "entry": "src/server.ts" }` and `"outputMode": "server"`, as
`ng new --ssr` writes them. The output has the folders of the CLI, `dist/blog/browser` and
`dist/blog/server/server.mjs`:

```typescript
import { angular } from '@oxc-angular/vite'
import { defineConfig } from 'vite'

export default defineConfig(({ command }) => ({
  plugins: [
    angular({
      tsconfig: 'tsconfig.app.json',
      typeCheck: true,
      strictInjectionParameters: true,
      outputMode: 'server',
    }),
  ],
  server: { port: 4200 },
  // Not the pages in an old output of the CLI, whose scripts Vite does not find
  optimizeDeps: { entries: ['index.html'] },
  // `vite build` builds the client and then the server
  builder: {},
  build: { outDir: 'dist/blog/browser' },
  environments: {
    client: {},
    ssr: {
      // The server runs without node_modules, as that of the CLI
      resolve: { noExternal: command === 'build' ? true : undefined },
      build: {
        outDir: 'dist/blog/server',
        copyPublicDir: false,
        rolldownOptions: {
          input: { server: 'src/server.ts' },
          output: { entryFileNames: '[name].mjs', chunkFileNames: 'chunk-[hash].mjs' },
        },
      },
    },
  },
}))
```

`index.html` is as in step 5, and `src/main.server.ts` needs the import of `@angular/localize/init` if the project
uses `$localize` or `i18n` attributes but has no translations (step 6). Without it the server fails with
`$localize is not defined`. An app
with zone.js imports it only in `src/main.ts`: the server gets `zone.js/node` by itself. `app.routes.server.ts`,
`provideClientHydration` with its features, `ngCspNonce` and the app shell need no change. The scripts are
`"build": "vite build"` and, as before, `"serve:ssr:blog": "node dist/blog/server/server.mjs"`.

<!-- prettier-ignore -->
| `angular.json` | Vite |
| --- | --- |
| `outputMode: "static"` with an `ssr.entry` | `outputMode: 'static'`, and `environments.ssr.build.outDir: '.angular/server'`. The build still needs a server, but you do not deploy it |
| `outputMode: "static"` without one | The same, with the file [below](#a-static-site-without-srcserverts) as `input` |
| `externalDependencies` | `environments.ssr.resolve.external: ['express']`, next to `noExternal: true`. Never a package with Angular code, which needs the linker |
| `ssr.platform: "neutral"` | `environments.ssr.build.rolldownOptions.platform: 'neutral'`, and a `server.ts` with `AngularAppEngine` and `createRequestHandler` |
| `extractLicenses` | `environments.client.build.license: { fileName: '3rdpartylicenses.txt' }`. In the `build` at the top, the server gets a file, too |

Vite does not minify the server, so it can be twice as big as that of the CLI. `environments.ssr.build.minify: true`
makes it about as big. A `minify` in the `build` at the top is for the server, too.

## `src/server.ts`

`security.allowedHosts` of `angular.json` moves into the code. Without it, every page of a build is a 400, also on
`localhost`. This is the only change of the file:

```typescript
const angularApp = new AngularNodeAppEngine({ allowedHosts: ['localhost', '*.example.com'] })
```

Take the hosts from `angular.json`. If its list is empty, as `ng new` writes it, they come from the variable
`NG_ALLOWED_HOSTS` of the deployment, which works as before: change nothing then. An old `server.ts` with
`CommonEngine` works, but without event replay and `@defer (hydrate on interaction)`, and it has to read
`browser/index.html`, since there is no `server/index.server.html`. Move it to `AngularNodeAppEngine` first, while the
CLI is still there.

## A static site without `src/server.ts`

`src/prerender.ts`, with `rolldownOptions: { input: 'src/prerender.ts' }` for the environment `ssr`:

```typescript
import { AngularAppEngine, createRequestHandler } from '@angular/ssr'

const angularApp = new AngularAppEngine()

/** Renders the pages of the static site: the build and the dev server load this file. */
export const reqHandler = createRequestHandler((request) => angularApp.handle(request))
```

## What has no equivalent

- `prerender.routesFile` and `prerender.discoverRoutes`: name the routes in `app.routes.server.ts`, with
  `getPrerenderParams`.
- `prerender.format: "file"`: a page is always `<route>/index.html`.
- `prerendered-routes.json` is not written.
- `vite build --watch` prerenders nothing. The server renders these pages then.
- `security.autoCsp`: the pages have inline scripts, also `index.csr.html`. Put `ngCspNonce="…"` on the app root and
  allow this nonce in the policy. If the app uses no event replay and no `@defer (hydrate …)`,
  `angular({ inlineCriticalCss: false })` is enough: the pages then have no inline script that runs.

## Check

1. `npx vite build` says how many routes it prerendered. It has to be the number of the CLI. If a page throws there,
   the build fails and removes the files that it wrote. To look at that server, build it with `prerender: false` and
   without `outputMode`.
2. `node dist/blog/server/server.mjs`, and for each kind of route (prerendered, server, client, redirect, 404, API)
   compare the status, the headers and the HTML with those of the CLI's server. These differences are fine: names and
   full paths of the assets, `crossorigin`, the module scripts in the `<head>`, and other numbers in the IDs of
   `ng-state`. `vite preview` is no check: it shows the home page for a prerendered `/about`.
3. The same in the dev server, `npx vite`, with a cold cache (delete `node_modules/.vite` first). Its lines
   `Sourcemap for "…/@angular/platform-server/…" points to …` are harmless.
4. In a browser: the page hydrates (a click works), and the console is empty.

If the pages have `i18n` blocks, they hydrate only with `provideClientHydration(withI18nSupport())`, as with the CLI.
