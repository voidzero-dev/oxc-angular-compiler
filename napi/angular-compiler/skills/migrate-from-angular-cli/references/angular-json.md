# Options of `angular.json` in Vite

For the builders `@angular/build:application` and `:dev-server`, and what the older
`@angular-devkit/build-angular` has besides. Names in the right column are options of `vite.config.mts`,
and `angular({ … })` are options of the plugin. "Not compared" means that it ran in Vite, but nobody
compared it with the CLI: check it.

- [Build](#build), [output](#output), [dev server](#dev-server), [tsconfig](#tsconfig),
  [what has no equivalent](#what-has-no-equivalent)
- With more to say: [configurations](#configurations), [assets](#assets), [scripts](#scripts),
  [stylesheets with `inject: false`](#stylesheets-with-inject-false),
  [Tailwind and PostCSS](#tailwind-and-postcss), [`loader`](#loader), [web workers](#web-workers),
  [`externalDependencies`](#externaldependencies), [proxy](#proxy), [budgets](#budgets)

The plugins on this page are small and belong into the project: into `vite.config.mts`, or into a file next
to it that ends in `.mts`. Do not add one that the project does not need.

## Build

| `angular.json`                                       | Vite                                                                                                                                                                                                                                                                                     |
| ---------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `browser`, old: `main`                               | `<script type="module" src="/src/main.ts"></script>` in `index.html`                                                                                                                                                                                                                     |
| `index`                                              | `index.html` in the root. For another page in one configuration: a plugin `{ name: 'index-html', transformIndexHtml: { order: 'pre', handler: (html) => (mode === 'staging' ? readFileSync('src/index.staging.html', 'utf8') : html) } }`; that page needs the links and the script, too |
| `index.output`                                       | Nothing. Rename the file after the build                                                                                                                                                                                                                                                 |
| `polyfills`                                          | The first imports of `src/main.ts`. They run after `scripts`, with the CLI before them                                                                                                                                                                                                   |
| `tsConfig`                                           | `angular({ tsconfig: 'tsconfig.app.json' })`                                                                                                                                                                                                                                             |
| `assets`                                             | [Assets](#assets)                                                                                                                                                                                                                                                                        |
| `styles`                                             | A `<link rel="stylesheet" href="/src/styles.scss" />` for each one, in their order. A build makes one file of them. The `bundleName` is gone. `inject: false`: [below](#stylesheets-with-inject-false)                                                                                   |
| `scripts`                                            | [Scripts](#scripts)                                                                                                                                                                                                                                                                      |
| `inlineStyleLanguage: "scss"`                        | `angular({ inlineStylesExtension: 'scss' })`                                                                                                                                                                                                                                             |
| `stylePreprocessorOptions.includePaths`              | `css: { preprocessorOptions: { scss: { loadPaths: ['src/styles/shared'] } } }`, for Less `less: { paths: ['src/less'] }` (not compared)                                                                                                                                                  |
| `stylePreprocessorOptions.sass.silenceDeprecations`  | `css: { preprocessorOptions: { scss: { silenceDeprecations: ['import'] } } }`                                                                                                                                                                                                            |
| `define`                                             | `define`, with the same values                                                                                                                                                                                                                                                           |
| `fileReplacements`                                   | `angular({ fileReplacements })` with `replace` and `with`, also for `.json` files                                                                                                                                                                                                        |
| `loader`, `import … with { loader: 'text' }`         | [`loader`](#loader)                                                                                                                                                                                                                                                                      |
| `conditions: ["custom"]`                             | `resolve: { conditions: ['custom'] }`                                                                                                                                                                                                                                                    |
| `externalDependencies`                               | [Below](#externaldependencies)                                                                                                                                                                                                                                                           |
| `allowedCommonJsDependencies`                        | Nothing. Vite does not warn                                                                                                                                                                                                                                                              |
| `webWorkerTsConfig`                                  | Nothing. The CLI does not check workers in a build either. To check them: `npx oxc-ngc -p tsconfig.worker.json`                                                                                                                                                                          |
| `new Worker(new URL('./x.worker', import.meta.url))` | Nothing, but see [web workers](#web-workers)                                                                                                                                                                                                                                             |
| `preserveSymlinks`                                   | `resolve: { preserveSymlinks: true }`                                                                                                                                                                                                                                                    |
| `aot: false`                                         | `angular({ jit: true })` (not compared)                                                                                                                                                                                                                                                  |
| `.browserslistrc`                                    | Not read. Without the file there is nothing to do. With one: `npm i -D browserslist-to-esbuild`, `build: { target: browserslistToEsbuild() }` (not compared)                                                                                                                             |
| `localize`, `i18nMissingTranslation`                 | [i18n.md](i18n.md)                                                                                                                                                                                                                                                                       |
| `serviceWorker`, `ngswConfigPath`                    | [service-worker.md](service-worker.md)                                                                                                                                                                                                                                                   |
| `server`, `ssr`, `outputMode`, `prerender`           | [ssr.md](ssr.md)                                                                                                                                                                                                                                                                         |

## Output

| `angular.json`                                                             | Vite                                                                                                                                                                                                                           |
| -------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `outputPath: "dist/shop"`, or no option                                    | `build: { outDir: 'dist/shop/browser' }`: the CLI adds `browser`. Vite's own default is `dist`                                                                                                                                 |
| `outputPath.browser: ""`                                                   | `build: { outDir: 'dist/shop' }`                                                                                                                                                                                               |
| Files next to `index.html`, not in `assets`                                | `build: { assetsDir: '' }`, only in the config: on the command line it fails                                                                                                                                                   |
| `deleteOutputPath: false`                                                  | `build: { emptyOutDir: false }`. An `outDir` outside of Vite's root is only emptied with `emptyOutDir: true`                                                                                                                   |
| `baseHref`, `--base-href /shop/`                                           | `<base href="%BASE_URL%" />` in `index.html`, and `vite build --base=/shop/` or `base`. With SSR write the path out, see [ssr.md](ssr.md#base-path)                                                                            |
| `deployUrl`                                                                | `base: command === 'build' ? 'https://cdn.example.com/x/' : '/'`, and `<base href="/shop/" />` written out                                                                                                                     |
| `outputHashing: "none"`                                                    | `build: { rolldownOptions: { output: { entryFileNames: 'assets/[name].js', chunkFileNames: 'assets/[name].js', assetFileNames: 'assets/[name][extname]' } } }`. For `"all"` there is nothing to do                             |
| `namedChunks`                                                              | Nothing, chunks have names                                                                                                                                                                                                     |
| `sourceMap`                                                                | `build: { sourcemap: true }`, or `'hidden'`. `vendor`: `angular({ sourceMap: { vendor: true } })`, too. A build has no source maps for CSS                                                                                     |
| `optimization: false`                                                      | `build: { minify: false }`; for a build in development mode see [configurations](#configurations)                                                                                                                              |
| `optimization.styles.minify`                                               | `build: { cssMinify: false }`                                                                                                                                                                                                  |
| `extractLicenses`                                                          | `build: { license: { fileName: '3rdpartylicenses.txt' } }`. The file is in `outDir`, the CLI has it one folder above                                                                                                           |
| `subresourceIntegrity`                                                     | `npm i -D vite-plugin-sri3`, and `sri()` as the last plugin                                                                                                                                                                    |
| `crossOrigin`                                                              | Vite writes `crossorigin` on its tags, the CLI does not by default. To change it: `{ name: 'cross-origin', enforce: 'post', transformIndexHtml: { order: 'post', handler: (html) => html.replaceAll(' crossorigin ', ' ') } }` |
| old: `vendorChunk`, `commonChunk`, `buildOptimizer`, `resourcesOutputPath` | Nothing for the first three. The last is `build.assetsDir`                                                                                                                                                                     |

Vite writes files below 4 kB into the code as data URIs, the CLI never does. If the Content Security
Policy of the site forbids `data:`, set `build: { assetsInlineLimit: 0 }`.

## Dev server

| `angular.json`, target `serve` | Vite                                                                                                                                                                                            |
| ------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `port`, `host`                 | `server: { port: 4200, host: '0.0.0.0' }`. If the port is taken, Vite takes the next one, unless `strictPort: true`                                                                             |
| `proxyConfig`                  | [Proxy](#proxy)                                                                                                                                                                                 |
| `ssl`                          | `npm i -D @vitejs/plugin-basic-ssl`, `plugins: [basicSsl()]`; with `sslKey` and `sslCert`: `server: { https: { key: readFileSync('key.pem'), cert: readFileSync('cert.pem') } }` (not compared) |
| `headers`, `allowedHosts`      | The same in `server` (not compared)                                                                                                                                                             |
| `servePath`                    | `base`                                                                                                                                                                                          |
| `ng serve -c production`       | `vite build && vite preview`. `vite --mode production` only takes the files of that mode                                                                                                        |
| `hmr: false`                   | Not `server.hmr: false`, which also stops the reloads. A plugin: `{ name: 'reload-only', apply: 'serve', handleHotUpdate({ server }) { server.ws.send({ type: 'full-reload' }); return [] } }`  |
| `liveReload: false`            | `server: { hmr: false }`                                                                                                                                                                        |
| `prebundle.exclude`            | `optimizeDeps: { exclude: ['pkg'] }`, never for a package with Angular classes: the page breaks                                                                                                 |
| `poll`, `watch: false`         | `server: { watch: { usePolling: true, interval: 300 } }`, `server: { watch: null }` (not compared)                                                                                              |

In dev, Vite answers a URL that does not exist with `index.html` and 200. `ng serve` gives a 404 if the
name has an extension. So look at the content, not at the status, when you check an asset.

## tsconfig

| tsconfig                                                          | Vite                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| ----------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `paths`, `baseUrl`                                                | `resolve: { tsconfigPaths: true }`. A build finds them without it, the dev server and Vitest do not                                                                                                                                                                                                                                                                                                                                                               |
| `strictTemplates`, `extendedDiagnostics`, `typeCheckHostBindings` | Nothing, `typeCheck` reads them                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| Other `angularCompilerOptions`                                    | `angular()` has options of the same name: `strictInjectionParameters`, `strictStandalone`, `forbidOrphanComponents`, `onlyExplicitDeferDependencyImports`, `preserveWhitespaces`, `compileNonExportedClasses`, `legacyOptionalChaining`, `enableTemplateSourceLocations`, `enableI18nLegacyMessageIdFormat`, `i18nPreserveWhitespaceForLegacyExtraction`, `i18nNormalizeLineEndingsInICUs`, `compilationMode`. The plugin warns if the tsconfig has another value |

## What has no equivalent

| Option                                   | What to do                                                                                                                                                                                                          |
| ---------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `budgets`                                | `build.chunkSizeWarningLimit` only warns. For `initial` there is a [plugin](#budgets) that can fail the build; for the other types there is nothing                                                                 |
| `security.autoCsp`                       | Vite writes no inline scripts, so a policy without hashes can do: `<meta http-equiv="Content-Security-Policy" content="script-src 'self'; object-src 'none'; base-uri 'self'" />`. The plugin supports `ngCspNonce` |
| `optimization.styles.inlineCritical`     | Nothing for a page that the browser renders. Pages from the server have it (`inlineCriticalCss` of the plugin)                                                                                                      |
| `optimization.fonts.inline`              | The links to Google Fonts stay, and the browser loads them                                                                                                                                                          |
| `prerender.routesFile`, `discoverRoutes` | See [ssr.md](ssr.md#what-has-no-equivalent)                                                                                                                                                                         |

`ng deploy`, `ng e2e` and other targets that start `build` or `serve` of `angular.json` still use the CLI
then. Tell the user, and look at how the tool takes a folder or a URL.

## Configurations

There is one mode for each configuration, and one for each combination that is in use
(`ng build -c production,staging`): `vite build --mode staging`. Merge by hand as the CLI does: the later
configuration replaces the whole value of an option. If `production` has a `define` and `staging` has one,
`production,staging` has only that of `staging`.

```typescript
const environments: Record<string, string> = {
  production: 'src/environments/environment.prod.ts',
  staging: 'src/environments/environment.staging.ts',
}

export default defineConfig(({ mode }) => ({
  plugins: [
    angular({
      tsconfig: 'tsconfig.app.json',
      fileReplacements: environments[mode]
        ? [{ replace: 'src/environments/environment.ts', with: environments[mode] }]
        : [],
    }),
  ],
}))
```

`vite build` builds for production in every mode. `ng build -c development`, with `window.ng` and the
messages of the development mode, is
`NODE_ENV=development vite build --mode development --minify false --sourcemap`. The variable has to be
there before Vite starts, or be set in the config, which works on Windows too. In a file
`.env.development` it has no effect on Angular:

```typescript
export default defineConfig(({ mode }) => {
  const development = mode === 'development'
  if (development) process.env.NODE_ENV = 'development'
  return {
    plugins: [angular({ tsconfig: 'tsconfig.app.json' })],
    build: { minify: !development, sourcemap: development },
  }
})
```

## Assets

`{ "glob": "**/*", "input": "public" }` needs nothing: `public` is what Vite takes too. For one other
folder whose files go to the root of the site there is `publicDir`.

For everything else, `npm i -D vite-plugin-static-copy`. `stripBase` is the number of folders of `input`:

```typescript
import { viteStaticCopy } from 'vite-plugin-static-copy'

viteStaticCopy({
  targets: [
    // "src/assets"
    { src: ['src/assets/**/*', '!**/.gitkeep'], dest: 'assets', rename: { stripBase: 2 } },
    // "src/favicon.ico"
    { src: 'src/favicon.ico', dest: '.', rename: { stripBase: true } },
    // { "glob": "**/*.svg", "input": "src/icons", "ignore": ["skip.svg"], "output": "icons" }
    {
      src: ['src/icons/**/*.svg', '!src/icons/skip.svg'],
      dest: 'icons',
      rename: { stripBase: 2 },
    },
    // { "glob": "LICENSE.md", "input": "node_modules/normalize.css", "output": "licenses" }
    {
      src: 'node_modules/normalize.css/LICENSE.md',
      dest: 'licenses',
      rename: { stripBase: true },
    },
  ],
})
```

The URLs are those of the CLI, in dev and in a build. A `url('/assets/bg.svg')` in a stylesheet works, and
Vite says about it that it "didn't resolve at build time", which is fine. If the user agrees, moving the
files to `public/` is simpler and needs no package. Then change `assets` in `angular.json`, too.

## Scripts

`scripts` are classic scripts, whose variables are global. This plugin makes one file of them, as the CLI
does, which runs before the app, in dev and in a build. It does not minify them:

```typescript
import { readFileSync } from 'node:fs'

import type { Plugin, ResolvedConfig } from 'vite'

/** The `scripts` of angular.json: classic scripts, joined to one file that runs before the app. */
const globalScripts = (files: string[]): Plugin => {
  let config: ResolvedConfig
  const read = () => files.map((file) => readFileSync(file, 'utf8')).join('\n;\n')
  return {
    name: 'global-scripts',
    configResolved(resolved) {
      config = resolved
    },
    configureServer({ middlewares }) {
      middlewares.use((req, res, next) => {
        if (req.url?.split('?')[0] !== `${config.base}scripts.js`) return next()
        res.setHeader('Content-Type', 'text/javascript')
        res.end(read())
      })
    },
    buildStart() {
      if (config.command === 'build') {
        this.emitFile({ type: 'asset', name: 'scripts.js', source: read() })
      }
    },
    transformIndexHtml: {
      order: 'post',
      handler(_html, { bundle }) {
        const built = Object.values(bundle ?? {}).find(
          (file) => file.type === 'asset' && file.names.includes('scripts.js'),
        )
        const src = config.base + (built?.fileName ?? 'scripts.js')
        return [{ tag: 'script', attrs: { defer: true, src }, injectTo: 'head-prepend' }]
      },
    },
  }
}

// plugins: [globalScripts(['node_modules/jquery/dist/jquery.min.js', 'src/legacy/global.js'])]
```

A script with `inject: false` is an [asset](#assets) with a fixed name:
`{ src: 'src/legacy/widget.js', dest: '.', rename: { stripBase: true } }` is `/widget.js`.

## Stylesheets with `inject: false`

`{ "input": "src/themes/dark.scss", "bundleName": "dark", "inject": false }` is a stylesheet at `/dark.css`
that the app loads itself. The simple way changes the code of the app, so ask first:
`import darkUrl from '../themes/dark.scss?url'`, and use `darkUrl` in the link. This plugin keeps the URL:

```typescript
import type { Plugin } from 'vite'

/** The `styles` of angular.json with `inject: false`: name -> file, at /name.css. */
const stylesheets = (files: Record<string, string>): Plugin => ({
  name: 'stylesheets',
  config: () => ({
    build: {
      rolldownOptions: {
        input: { index: 'index.html', ...files },
        output: {
          assetFileNames: ({ names }) =>
            names.some((name) => name.endsWith('.css') && name.slice(0, -4) in files)
              ? '[name][extname]'
              : 'assets/[name]-[hash][extname]',
        },
      },
    },
  }),
  configureServer({ config, middlewares }) {
    middlewares.use((req, _res, next) => {
      for (const [name, file] of Object.entries(files)) {
        if (req.url?.split('?')[0] === `${config.base}${name}.css`) {
          req.url = `${config.base}${file}?direct`
        }
      }
      next()
    })
  },
})

// plugins: [stylesheets({ dark: 'src/themes/dark.scss' })]
```

## Tailwind and PostCSS

Vite reads `.postcssrc.json`, and not `postcss.config.json`: rename that file. For Tailwind 4, keep
`@tailwindcss/postcss`:

```json
{ "plugins": { "@tailwindcss/postcss": {} } }
```

Do not go to `@tailwindcss/vite` if stylesheets of components use `@apply`: the plugin does not see them,
and the `@apply` stays in the CSS without a message.

The CLI finds a `tailwind.config.js` (Tailwind 3) without a PostCSS config, Vite does not. It needs a
`.postcssrc.json` with `tailwindcss` and `autoprefixer` as plugins, and both packages. This was not tried.

## `loader`

Without it, `import text from './a.txt'` gives a URL and not the text, and nothing says so. In the imports:
`./a.txt?raw` for `text`, `./a.bin?url&no-inline` for `file`, `./a.png?inline` for `dataurl`. The types are
in `vite/client`. To leave the imports as they are, a plugin:

```typescript
import { readFile } from 'node:fs/promises'
import { extname } from 'node:path'

import type { Plugin } from 'vite'

/** The option `loader` of angular.json. */
const loader = (
  loaders: Record<string, 'text' | 'binary' | 'file' | 'dataurl' | 'empty'>,
): Plugin => {
  const queries = {
    text: '?raw',
    file: '?url&no-inline',
    dataurl: '?url&inline',
    binary: '?loader=binary',
    empty: '?loader=empty',
  }
  return {
    name: 'loader',
    enforce: 'pre',
    resolveId(source, importer, options) {
      const kind = loaders[extname(source)]
      // Not the files of stylesheets and of index.html
      if (!kind || !importer || !/\.[cm]?[jt]sx?($|\?)/.test(importer)) return
      return this.resolve(source + queries[kind], importer, { ...options, skipSelf: true })
    },
    load: {
      filter: { id: /\?loader=(binary|empty)$/ },
      async handler(id) {
        const [file, kind] = id.split('?loader=') as [string, string]
        if (kind === 'empty') return 'export default {};'
        this.addWatchFile(file)
        const base64 = await readFile(file, 'base64')
        return `export default Uint8Array.from(atob('${base64}'), (c) => c.charCodeAt(0));`
      },
    },
  }
}

// plugins: [loader({ '.txt': 'text', '.dat': 'binary' })]
```

`import x from './a.md' with { loader: 'text' }` is an error in Vite, unless this plugin has `'.md': 'text'`.
Write `./a.md?raw`.

## Web workers

In a build, neither the CLI nor Vite use `fileReplacements` and the Angular compiler for a worker. The dev
server of Vite does, so a worker can work there and fail in the build. If it needs one of the two:

```typescript
worker: {
  format: 'es',
  plugins: () => [angular({ tsconfig: 'tsconfig.app.json' })],
},
```

Give it the options of the first `angular()`, without `typeCheck`.

## `externalDependencies`

In a build, `build: { rolldownOptions: { external: ['ext-lib'] } }` and the import map in `index.html` do
it. In dev, the browser would get a URL of Vite that the import map does not have. This plugin does both:

```typescript
import type { Plugin } from 'vite'

/** `externalDependencies`: the browser loads these packages, through the import map of index.html. */
const externals = (names: string[]): Plugin[] => [
  {
    name: 'externals',
    enforce: 'pre',
    config: () => ({
      build: { rolldownOptions: { external: names } },
      optimizeDeps: { exclude: names },
    }),
    resolveId: (id) =>
      names.some((name) => id === name || id.startsWith(`${name}/`))
        ? { id, external: true }
        : undefined,
  },
  {
    name: 'externals-dev',
    apply: 'serve',
    // Vite writes `/@id/name`, which the import map does not know
    config: () => ({ server: { preTransformRequests: false } }),
    configResolved(config) {
      const prefix = new RegExp(`${config.base}@id/(?=(?:${names.join('|')})["'/])`, 'g')
      const transform = (code: string) =>
        code.includes('/@id/') ? code.replace(prefix, '') : undefined
      // After the plugin of Vite that writes them
      ;(config.plugins as Plugin[]).push({ name: 'externals-id', transform })
    },
  },
]
```

## Proxy

`server.proxy` takes `target`, `secure`, `changeOrigin` and `bypass` as they are, and keys such as
`"/api"` or `"^/api/.*"`. The rest has to change, and Vite says nothing if it does not:

| `proxy.conf.json`                        | `server.proxy`                                     |
| ---------------------------------------- | -------------------------------------------------- |
| `"pathRewrite": { "^/api": "/v2" }`      | `rewrite: (path) => path.replace(/^\/api/, '/v2')` |
| `"/api/**"`                              | `'/api/'`                                          |
| `"/api/*"`                               | a regular expression, see below                    |
| a list with `context: ["/api", "/auth"]` | one entry for each path                            |
| `logLevel`                               | nothing                                            |

`"/api/*"` matches one level, so it is this key:

```typescript
proxy: {
  '^/api/[^/?]*(?:\\?|$)': { target: 'http://localhost:3000' },
},
```

Check with a request for each entry: an answer that is `index.html` comes from Vite, not from the backend.
`ws` was not tried.

## Budgets

The budget `initial`, for what `index.html` loads before the first lazy route. The numbers are bytes, and
the CLI also counts `scripts`:

```typescript
import type { Plugin } from 'vite'

/** The budget `initial` of angular.json. */
const initialBudget = ({ warning, error }: { warning: number; error: number }): Plugin => ({
  name: 'initial-budget',
  apply: 'build',
  generateBundle: {
    order: 'post',
    handler(_options, bundle) {
      const files = new Set<string>()
      const add = (name: string) => {
        const chunk = bundle[name]
        if (chunk?.type !== 'chunk' || files.has(name)) return
        files.add(name)
        for (const css of chunk.viteMetadata?.importedCss ?? []) files.add(css)
        chunk.imports.forEach(add)
      }
      for (const file of Object.values(bundle)) {
        if (file.type === 'chunk' && file.isEntry) add(file.fileName)
      }
      let size = 0
      for (const name of files) {
        const file = bundle[name]
        if (file) size += Buffer.byteLength(file.type === 'chunk' ? file.code : file.source)
      }
      const message = `The initial files have ${(size / 1000).toFixed(2)} kB`
      if (size > error) this.error(`${message}, more than ${error / 1000} kB.`)
      if (size > warning) this.warn(`${message}, more than ${warning / 1000} kB.`)
    },
  },
})

// plugins: [initialBudget({ warning: 500_000, error: 1_000_000 })]
```

If it fails, the output folder has only the public files. In `angular.json`, `budgets` are mostly in the
configuration `production`. A build in development mode is much bigger, so leave the plugin out there.
