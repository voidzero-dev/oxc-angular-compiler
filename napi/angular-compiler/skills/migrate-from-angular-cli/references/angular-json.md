# Options of `angular.json` in Vite

For the builders `@angular/build:application` and `:dev-server`, and what the older `@angular-devkit/build-angular`
has besides. Names in the right column are options of `vite.config.mts`, and `angular({ … })` are options of the
plugin. "Not compared" means that it ran in Vite, but nobody compared it with the CLI: check it.

- [Build](#build), [output](#output), [dev server](#dev-server), [tsconfig](#tsconfig),
  [what has no equivalent](#what-has-no-equivalent)
- With more to say: [configurations](#configurations), [assets](#assets), [scripts](#scripts),
  [Tailwind and PostCSS](#tailwind-and-postcss), [web workers](#web-workers), [proxy](#proxy), [budgets](#budgets),
  [symptoms](#symptoms)
- [plugins.md](plugins.md) has plugins for `loader`, `externalDependencies`, `styles` with `inject: false`, and
  `require('…')` in the code

The plugins here are small and belong into the project: into `vite.config.mts`, or into a file next to it, such as
`vite-plugins.mts`. Import that one as `./vite-plugins.mjs`, the name that TypeScript wants for a `.mts` file. Do not
add a plugin that the project does not need.

## Build

<!-- prettier-ignore -->
| `angular.json` | Vite |
| --- | --- |
| `browser`, old: `main` | `<script type="module" src="/src/main.ts"></script>` in `index.html` |
| `index` | `index.html` in the root. For another page in one configuration: a plugin `{ name: 'index-html', transformIndexHtml: { order: 'pre', handler: (html) => (mode === 'staging' ? readFileSync('src/index.staging.html', 'utf8') : html) } }`; that page needs the links and the script, too |
| `index.output` | Nothing. Rename the file after the build |
| `polyfills` | Step 6 of the skill. They run after `scripts`, with the CLI before them |
| `tsConfig` | `angular({ tsconfig: 'tsconfig.app.json' })` |
| `assets` | [Assets](#assets) |
| `styles` | A `<link rel="stylesheet" href="/src/styles.scss" />` for each one, in their order. A build makes one file of them. The `bundleName` is gone. `inject: false`: [plugins.md](plugins.md#stylesheets-with-inject-false) |
| `scripts` | [Scripts](#scripts) |
| `inlineStyleLanguage: "scss"` | `angular({ inlineStylesExtension: 'scss' })` |
| `stylePreprocessorOptions.includePaths` | `css: { preprocessorOptions: { scss: { loadPaths: ['src/styles/shared'] } } }`, for Less `less: { paths: ['src/less'] }` (not compared). Vite does not find a relative `url()` in a partial from there. It does with an alias for the name in the `@use`: `resolve: { alias: [{ find: /^fonts$/, replacement: resolve('src/styles/shared/_fonts.scss') }] }` |
| `stylePreprocessorOptions.sass.silenceDeprecations` | `css: { preprocessorOptions: { scss: { silenceDeprecations: ['import'] } } }` |
| `define` | `define`, with the same values |
| `fileReplacements` | `angular({ fileReplacements })` with `replace` and `with`, also for `.json` files |
| `loader`, `import … with { loader: 'text' }` | [plugins.md](plugins.md#loader) |
| `conditions: ["custom"]` | `resolve: { conditions: ['custom'] }` |
| `externalDependencies` | [plugins.md](plugins.md#externaldependencies) |
| `allowedCommonJsDependencies` | Nothing. Vite does not warn |
| `webWorkerTsConfig` | Nothing. The CLI does not check workers in a build either. To check them: `npx oxc-ngc -p tsconfig.worker.json` |
| `new Worker(new URL('./x.worker', import.meta.url))` | Add `{ type: 'module' }` as the second argument, which the CLI does not need: without it, a worker with imports does not start in dev. See also [web workers](#web-workers) |
| `preserveSymlinks` | `resolve: { preserveSymlinks: true }` |
| `aot: false` | `angular({ jit: true })` (not compared) |
| `.browserslistrc` | Not read. Without the file there is nothing to do. With one: `npm i -D browserslist-to-esbuild`, `build: { target: browserslistToEsbuild() }` |
| `localize`, `i18nMissingTranslation` | [i18n.md](i18n.md) |
| `serviceWorker`, `ngswConfigPath` | [service-worker.md](service-worker.md) |
| `server`, `ssr`, `outputMode`, `prerender` | [ssr.md](ssr.md) |

## Output

<!-- prettier-ignore -->
| `angular.json` | Vite |
| --- | --- |
| `outputPath: "dist/shop"`, or no option | `build: { outDir: 'dist/shop/browser' }`: the CLI adds `browser`. Vite's own default is `dist` |
| `outputPath.browser: ""` | `build: { outDir: 'dist/shop' }` |
| Files next to `index.html`, not in `assets` | `build: { assetsDir: '' }`, only in the config: on the command line it fails |
| `deleteOutputPath: false` | `build: { emptyOutDir: false }`. An `outDir` outside of Vite's root is only emptied with `emptyOutDir: true` |
| `baseHref`, `--base-href /shop/` | `<base href="%BASE_URL%" />` in `index.html`, and `vite build --base=/shop/` or `base` |
| `deployUrl` | `base: command === 'build' ? 'https://cdn.example.com/x/' : '/'`, and `<base href="/shop/" />` written out |
| `outputHashing: "none"` | `build: { rolldownOptions: { output: { entryFileNames: 'assets/[name].js', chunkFileNames: 'assets/[name].js', assetFileNames: 'assets/[name][extname]' } } }`. For `"all"` there is nothing to do |
| `namedChunks` | Nothing, chunks have names |
| `sourceMap` | `build: { sourcemap: true }`, or `'hidden'`. `vendor`: `angular({ sourceMap: { vendor: true } })`, too. A build has no source maps for CSS |
| `statsJson` | Vite does not write that file |
| `optimization: false` | `build: { minify: false }`; for a build in development mode see [configurations](#configurations) |
| `optimization.styles.minify` | `build: { cssMinify: false }` |
| `optimization.styles.inlineCritical` | On by default in production builds of the CLI, also if `angular.json` does not name it. App without a server: `npm i -D beasties`, `angular({ inlineCriticalCss: true })`. With a server it is on, unless `inlineCriticalCss: false` |
| `extractLicenses` | On by default in the CLI, also if `angular.json` does not name it. `build: { license: { fileName: '3rdpartylicenses.txt' } }`. The file is in `outDir`, the CLI has it one folder above |
| `subresourceIntegrity` | `npm i -D vite-plugin-sri3`, and `sri()` as the last plugin |
| `crossOrigin` | Vite writes `crossorigin` on its tags, the CLI does not by default. To change it: `{ name: 'cross-origin', enforce: 'post', transformIndexHtml: { order: 'post', handler: (html) => html.replaceAll(' crossorigin ', ' ') } }` |
| old: `vendorChunk`, `commonChunk`, `buildOptimizer`, `resourcesOutputPath` | Nothing for the first three. The last is `build.assetsDir` |

Vite writes files below 4 kB into the code as data URIs, the CLI never does. If the Content Security Policy of the
site forbids `data:`, set `build: { assetsInlineLimit: 0 }`.

In a big app, Vite can split what the first page needs into more than a hundred files, each with a link in
`index.html`. The CLI has one or two. With this, Vite has too:

```typescript
build: {
  rolldownOptions: {
    output: { codeSplitting: { groups: [{ name: 'initial', tags: ['$initial'] }] } },
  },
},
```

## Dev server

<!-- prettier-ignore -->
| `angular.json`, target `serve` | Vite |
| --- | --- |
| `port`, `host` | `server: { port: 4200, host: '0.0.0.0' }`. If the port is taken, Vite takes the next one, unless `strictPort: true` |
| `proxyConfig` | [Proxy](#proxy) |
| `ssl` | `npm i -D @vitejs/plugin-basic-ssl`, `plugins: [basicSsl()]`; with `sslKey` and `sslCert`: `server: { https: { key: readFileSync('key.pem'), cert: readFileSync('cert.pem') } }` (not compared) |
| `headers`, `allowedHosts` | The same in `server` (not compared) |
| `servePath` | `base` |
| `ng serve -c production` | `vite build && vite preview`. `vite --mode production` only takes the files of that mode |
| `hmr: false` | Not `server.hmr: false`, which also stops the reloads. A plugin: `{ name: 'reload-only', apply: 'serve', handleHotUpdate({ server }) { server.ws.send({ type: 'full-reload' }); return [] } }` |
| `liveReload: false` | `server: { hmr: false }` |
| `prebundle.exclude` | `optimizeDeps: { exclude: ['pkg'] }`. If `pkg` imports a library that is in the app only through other packages, add that to `optimizeDeps.include`, or dev loads it twice. For `@angular/common`, the plugin does it |
| `poll`, `watch: false` | `server: { watch: { usePolling: true, interval: 300 } }`, `server: { watch: null }` (not compared) |

In dev, Vite answers a URL that does not exist with `index.html` and 200. `ng serve` gives a 404 if the name has an
extension. So look at the content, not at the status, when you check an asset.

## tsconfig

<!-- prettier-ignore -->
| tsconfig | Vite |
| --- | --- |
| `paths`, `baseUrl` | Nothing, `angular()` with `tsconfig` turns on `resolve.tsconfigPaths`. Only an entry that ends in `.d.ts` has to lose the extension |
| `strictTemplates`, `extendedDiagnostics`, `typeCheckHostBindings` | Nothing, `typeCheck` reads them |
| Other `angularCompilerOptions` | Nothing, `angular()` uses them. Only `compilationMode` has to be an option of `angular()`, for a library |

## What has no equivalent

<!-- prettier-ignore -->
| Option | What to do |
| --- | --- |
| `budgets` | `build.chunkSizeWarningLimit` only warns. For `initial` there is a [plugin](#budgets) that can fail the build; for the other types there is nothing |
| `security.autoCsp` | Without a server and without `inlineCriticalCss: true`, no inline script is added to the page, and a policy without hashes can do: `<meta http-equiv="Content-Security-Policy" content="script-src 'self'; object-src 'none'; base-uri 'self'" />`. With a server, this policy leaves the pages without styles, those with `RenderMode.Client` too: see [ssr.md](ssr.md#what-has-no-equivalent) |
| `optimization.fonts.inline` | The links to Google Fonts stay, and the browser loads them |
| `prerender.routesFile`, `discoverRoutes` | See [ssr.md](ssr.md#what-has-no-equivalent) |

`ng deploy`, `ng e2e` and other targets that start `build` or `serve` of `angular.json` still use the CLI then. Tell
the user, and look at how the tool takes a folder or a URL.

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

`vite build` builds for production in every mode. `ng build -c development`, with `window.ng` and the messages of the
development mode, is `NODE_ENV=development vite build --mode development --minify false --sourcemap`. The variable can
also be in a file `.env.development`, or be set in the config, both of which work on Windows too:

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

`{ "glob": "**/*", "input": "public" }` needs nothing: `public` is what Vite takes too. For one other folder whose
files go to the root of the site there is `publicDir`.

For everything else, `npm i -D vite-plugin-static-copy`. `stripBase` is the number of folders of `input`, without a
`../` at its start: 3 for `src: '../../libs/kit/assets/**/*'`:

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

The URLs are those of the CLI, in dev and in a build. A `url('/assets/bg.svg')` in a stylesheet works, and Vite says
about it that it "didn't resolve at build time", which is fine for a URL that starts with `/`. With a relative one the
file is missing: see `includePaths` [above](#build). If the user agrees, moving the files to `public/` is simpler and
needs no package. Then change `assets` in `angular.json`, too.

A string in `assets` keeps its path below `sourceRoot`: with `"sourceRoot": "src/main/web"`, the files of
`"src/main/web/content"` are in `/content`, so that is `dest: 'content', rename: { stripBase: 4 }`.

## Scripts

`scripts` are classic scripts, whose variables are global. This plugin makes one file of them, as the CLI does, which
runs before the app, in dev and in a build:

```typescript
import { readFileSync } from 'node:fs'

import { minifySync, type Plugin, type ResolvedConfig } from 'vite'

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
      if (config.command !== 'build') return
      // Global names stay as they are: the file is no module
      const { code, errors } = minifySync('scripts.js', read())
      if (errors.length) this.error(errors[0].codeframe ?? errors[0].message)
      this.emitFile({
        type: 'asset',
        name: 'scripts.js',
        source: config.build.minify ? code : read(),
      })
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

Vite before 8.0.8 drops functions that such a script declares in a block (`if (x) { function f() {} }`): update it, or
emit `read()`.

A script with `inject: false` is an [asset](#assets) with a fixed name:
`{ src: 'src/legacy/widget.js', dest: '.', rename: { stripBase: true } }` is `/widget.js`.

## Tailwind and PostCSS

Vite reads `.postcssrc.json`, and not `postcss.config.json`: rename that file. For Tailwind 4, keep
`@tailwindcss/postcss`:

```json
{ "plugins": { "@tailwindcss/postcss": {} } }
```

Do not go to `@tailwindcss/vite` if stylesheets of components use `@apply`: the plugin does not see them, and the
`@apply` stays in the CSS, with a warning.

The CLI finds a `tailwind.config.js` (Tailwind 3) without a PostCSS config, Vite does not. It needs a `.postcssrc.json`
with `{ "plugins": { "tailwindcss": {} } }`, and no `autoprefixer`: a build adds the prefixes. The dev
server does not, so add it if you develop in Safari.

## Web workers

In a build, neither the CLI nor Vite use `fileReplacements` and the Angular compiler for a worker. The dev server of
Vite does, so a worker can work there and fail in the build. If it needs one of the two:

```typescript
worker: {
  format: 'es',
  plugins: () => [angular({ tsconfig: 'tsconfig.app.json' })],
},
```

Give it the options of the first `angular()`, without `typeCheck`.

## Proxy

`server.proxy` takes `target`, `secure`, `changeOrigin`, `ws` and `bypass` as they are, and keys such as `"/api"` or
`"^/api/.*"`. The rest has to change, and Vite says nothing if it does not:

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

## Budgets

The budget `initial`, for what `index.html` loads before the first lazy route, with the file of the
[scripts](#scripts). The numbers are bytes:

```typescript
import type { Plugin } from 'vite'

/** The budget `initial` of angular.json. */
const initialBudget = ({ warning, error }: { warning: number; error: number }): Plugin => ({
  name: 'initial-budget',
  apply: 'build',
  // Not the server
  applyToEnvironment: (environment) => environment.name === 'client',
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
        if (file.type === 'asset' && file.names.includes('scripts.js')) files.add(file.fileName)
      }
      let size = 0
      for (const name of files) {
        const file = bundle[name]
        const text = file?.type === 'chunk' ? file.code : (file?.source ?? '')
        size += typeof text === 'string' ? new TextEncoder().encode(text).length : text.length
      }
      const message = `The initial files have ${(size / 1000).toFixed(2)} kB`
      if (size > error) this.error(`${message}, more than ${error / 1000} kB.`)
      if (size > warning) this.warn(`${message}, more than ${warning / 1000} kB.`)
    },
  },
})

// plugins: [mode === 'production' && initialBudget({ warning: 500_000, error: 1_000_000 })]
```

`budgets` are mostly in the configuration `production`, and a build for development is much bigger. If the budget
fails, the output folder has only the public files.

## Symptoms

<!-- prettier-ignore -->
| Symptom | Cause and fix |
| --- | --- |
| `vite build --mode development` is minified, without `window.ng` | The mode does not change `NODE_ENV`: [configurations](#configurations) |
| `NG0201: No provider found`, only in dev, for something that is provided | A library is loaded twice, see `prebundle.exclude` under [dev server](#dev-server) |
| `Cannot use import statement outside a module` in dev | A web worker without `{ type: 'module' }`, see [build](#build) |
| `JIT compiler unavailable`, in a web worker of a build | [Web workers](#web-workers) need plugins of their own |
| The proxy answers with `index.html`, or the backend gets the old path | Globs and `pathRewrite` do nothing in Vite, without a word: [proxy](#proxy) |
| Sass: `Can't find stylesheet to import` for a package, or `… is not exported under the conditions ["sass", …` | Vite goes by the `exports` of the package, and the CLI also finds files that they do not name. An alias: `{ find: /^@acme\/theme\/core\//, replacement: resolve('node_modules/@acme/theme/core') + '/' }`, or for the package itself `{ find: /^@acme\/theme$/, replacement: resolve('node_modules/@acme/theme/_index.scss') }`. If scripts import that name too, take `loadPaths: ['node_modules']`, which does not find a relative `url()` in it, and no file that the `exports` do not name |
| `Module "constants" has been externalized for browser compatibility`, imported by a stylesheet | A partial of `includePaths` has the name of a module of Node.js. The CSS is right. An alias as in [build](#build) ends the warning |
| A font or an image of a stylesheet is missing, and Vite said `didn't resolve at build time` | A relative `url()` in a partial that Vite did not load itself: the alias for `includePaths` in [build](#build) |
| CSS rules are missing, without a message | `@use './components'` next to a file `_components.scss` and a folder `components/`: Sass takes the file, Vite the folder. Write `'./components.scss'`, or for a package an alias: `{ find: /([\\/]styles[\\/])components$/, replacement: '$1_components.scss' }`. The folders of such pairs: `find src -name '_*.scss' \| sed 's#_\([^/]*\)\.scss$#\1#' \| xargs ls -d 2>/dev/null` |
| Two builds of the same sources have one `.js.map` that differs | Vite 8.3 and older, if a file such as a font is part of the build. Update to 8.4 |
| Many warnings about `"use client"` | `build: { rolldownOptions: { checks: { moduleLevelDirective: false } } }` |
| `assets/` has big `*.worker-*.js` files | Vite also bundles the web workers of packages. A page loads them only when it starts them |
