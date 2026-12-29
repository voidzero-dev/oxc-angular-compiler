# Plugins for rare options of `angular.json`

Read only the part of the option that the project has. A plugin goes into `vite.config.mts` or into a file next to it.

- [`loader`](#loader), also for `import … with { loader: 'text' }`
- [`require('…')`](#require) in the code of the app
- [`externalDependencies`](#externaldependencies)
- [`styles` with `inject: false`](#stylesheets-with-inject-false)

## `loader`

Without it, `import text from './a.txt'` gives a URL and not the text, and nothing says so. In the imports:
`./a.txt?raw` for `text`, `./a.bin?url&no-inline` for `file`, `./a.png?inline` for `dataurl`. The types are in
`vite/client`. To leave the imports as they are, a plugin:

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
  }
  return {
    name: 'loader',
    enforce: 'pre',
    resolveId(source, importer, options) {
      const kind = loaders[extname(source)]
      // Not the files of stylesheets and of index.html
      if (!kind || !importer || !/\.[cm]?[jt]sx?($|\?)/.test(importer)) return
      if (kind === 'empty') return '\0loader-empty'
      return this.resolve(source + queries[kind], importer, { ...options, skipSelf: true })
    },
    load: {
      filter: { id: /\?loader=binary$|^\0loader-empty$/ },
      async handler(id) {
        if (id === '\0loader-empty') return 'export default {};'
        const file = id.replace('?loader=binary', '')
        this.addWatchFile(file)
        const base64 = await readFile(file, 'base64')
        return `export default Uint8Array.from(atob('${base64}'), (c) => c.charCodeAt(0));`
      },
    },
  }
}

// plugins: [loader({ '.txt': 'text', '.dat': 'binary' })]
```

`import x from './a.md' with { loader: 'text' }` is an error in Vite, unless this plugin has `'.md': 'text'`. Write
`./a.md?raw`.

## `require()`

The CLI bundles `require('./a.svg')` and `require('../package.json').version`. In dev, the browser has no `require`, and
in a build a file with a `loader` is a module instead of its text, without a message. This plugin makes imports of them.
It comes before `angular()`:

```typescript
import type { Plugin } from 'vite'

/** `require('…')` with a fixed name. A file that `values` matches is its content, everything else a module. */
const requireCalls = (values = /\.(?:json|svg)$/): Plugin => ({
  name: 'require-calls',
  enforce: 'pre',
  transform: {
    filter: { id: /\/src\/.*\.ts$/, code: /\brequire\(\s*['"]/ },
    handler(code) {
      let imports = ''
      const calls = /\brequire\(\s*(['"])([^'"]+)\1\s*\)/g
      const result = code.replace(calls, (_call, _quote, path: string, offset: number) => {
        imports += `import ${values.test(path) ? '' : '* as '}__require${offset} from '${path}'; `
        return `__require${offset}`
      })
      // On the first line, so the lines of the source map stay right
      return { code: imports + result, map: null }
    },
  },
})

// plugins: [requireCalls(), loader({ '.svg': 'text' }), angular({ … })]
```

## `externalDependencies`

In a build, `build: { rolldownOptions: { external: ['ext-lib'] } }` and the import map in `index.html` do it. In dev,
the browser would get a URL of Vite that the import map does not have. This plugin does both:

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

## Stylesheets with `inject: false`

`{ "input": "src/themes/dark.scss", "bundleName": "dark", "inject": false }` is a stylesheet at `/dark.css` that the
app loads itself. The simple way changes the code of the app, so ask first:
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
