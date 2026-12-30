/**
 * The files that `@angular/ssr` preloads for a lazy route, as the Angular CLI gives them
 * (@angular/build src/tools/angular/transformers/lazy-routes-transformer.ts and
 * src/utils/server-rendering/manifest.ts), with a small stand-in for `@angular/ssr`.
 */
import { readdirSync, readFileSync } from 'node:fs'
import { SourceMap } from 'node:module'
import { join } from 'node:path'

import { createBuilder, type InlineConfig } from 'vite'
import { describe, expect, it, vi } from 'vitest'

import { angular } from '../vite-plugin/index.js'
import { app, PAGE, project } from './fixtures/angular-ssr.js'

// The builds of one test can take seconds on a busy machine.
vi.setConfig({ testTimeout: 60_000 })

const ROUTES = `export const routes = [
  { path: 'a', loadComponent: () => import('./a').then((m) => m.A) }, { path: 'b', loadChildren: () => { return import('./dir/b') } },
  { path: 'c', loadComponent: function () { return import(\`./c.js\`).then((m) => m.C) } },
  { path: 'initial', loadComponent: () => import('./initial') },
  { path: 'none', loadComponent: () => Promise.resolve(ready), loadChildren: () => import(name) },
]
const ready = 'ready', name = './' + ready
`

/** The page of `/` shows what the manifest has for each route. */
const MAIN = app(
  `{ route: '/', renderMode: RenderMode.Prerender }`,
  `extract({ manifest }) {
    globalThis.entryPoints = manifest.entryPointToBrowserMapping
    return { routes: this.routes }
  },
  render() {
    const lists = routes.map(({ path, ɵentryName }) => {
      const files = ɵentryName && entryPoints?.[ɵentryName]
      return [path, ɵentryName, files ?? null, files?.map((file) => file.path)]
    })
    // Later versions of @angular/ssr leave out the duplicates in the lists of a route and its parent.
    const all = lists.flatMap(([, , files]) => files ?? [])
    return JSON.stringify({ lists, unique: new Set(all).size, all: all.map((file) => \`\${file}\`) })
  }`,
).replace(/^/, `import { routes } from './routes'\n`)

const FILES = {
  'main.js': `import '/src/initial.js'\nimport { routes } from '/src/routes.ts'\nglobalThis.routes = routes`,
  'src/routes.ts': ROUTES,
  'src/shared.js': 'export const shared = (name) => "shared " + name',
  'src/a.ts': `import { shared } from './shared.js'\nexport const A: string = shared('a')`,
  'src/dir/b.ts': `import { shared } from '../shared.js'\nexport const B: string = shared('b')`,
  'src/c.js': `import { initial } from './initial.js'\nexport const C = 'c' + initial`,
  // With an effect, or the bundler would leave the import of `main.js` out.
  'src/initial.js': `export const initial = 'initial'\nglobalThis.initial = initial`,
  'src/main.server.ts': MAIN,
}

async function build(root: string, config: InlineConfig = {}) {
  const builder = await createBuilder({
    configFile: false,
    root,
    logLevel: 'silent',
    builder: {},
    ...config,
    plugins: [
      angular({ workspaceRoot: root, zoneless: true, inlineCriticalCss: false }),
      config.plugins,
    ],
    environments: {
      client: { build: { outDir: 'dist/browser' } },
      ssr: {
        build: {
          outDir: 'dist/server',
          sourcemap: true,
          rolldownOptions: { input: { server: 'src/server.ts' } },
        },
      },
    },
  })
  await builder.buildApp()
}

type Lists = [path: string, name?: string, files?: string[], paths?: string[]][]

describe('lazy routes', () => {
  it('have the files that the browser loads for them', async () => {
    const root = project(FILES)
    for (const [config, base] of [
      [{}, '/assets/'],
      [{ base: '/app/' }, '/app/assets/'],
      [{ base: './' }, './assets/'],
      [
        { experimental: { renderBuiltUrl: (file) => `https://cdn.test/${file}` } },
        'https://cdn.test/assets/',
      ],
    ] as [InlineConfig, string][]) {
      await build(root, config)
      const page = readFileSync(join(root, 'dist/browser/index.html'), 'utf-8')
      const { lists, unique, all } = JSON.parse(page) as {
        lists: Lists
        unique: number
        all: string[]
      }
      const file = (name: string) =>
        base +
        readdirSync(join(root, 'dist/browser/assets')).find((path) => path.startsWith(`${name}-`))
      expect(lists).toEqual(
        (
          [
            ['a', 'src/a.ts', ['a', 'shared']],
            ['b', 'src/dir/b.ts', ['b', 'shared']],
            // The page loads what it shares with the route.
            ['c', 'src/c.js', ['c']],
          ] as const
        )
          .map(([path, name, files]): unknown => [path, name, files.map(file), files.map(file)])
          .concat([
            ['initial', 'src/initial.js', null, null],
            ['none', null, null, null],
          ]),
      )
      expect(all).toEqual(['a', 'shared', 'b', 'shared', 'c'].map(file))
      expect(unique).toBe(4)
    }
  })

  it('keep their place in the source map', async () => {
    const root = project(FILES)
    await build(root)
    const dir = join(root, 'dist/server')
    const [name, code] = readdirSync(dir, { recursive: true, encoding: 'utf-8' })
      .filter((path) => path.endsWith('.js'))
      .map((path) => [path, readFileSync(join(dir, path), 'utf-8')])
      .find(([, text]) => text.includes('ɵentryName:'))!
    const map = new SourceMap(JSON.parse(readFileSync(join(dir, `${name}.map`), 'utf-8')))
    const lines = code.split('\n')
    const source = ROUTES.split('\n')
    for (const text of ['loadComponent', 'loadChildren', "import('./dir/b')"]) {
      // The bundler writes the names of the files anew.
      const start = text.split("'", 1)[0]
      const line = lines.findIndex((value) => value.includes(start) && !value.includes('ɵ'))
      const last = text.startsWith('import') ? lines.findIndex((value) => /\/b-/.test(value)) : line
      const entry = map.findEntry(last, lines[last].indexOf(start))
      expect(entry).toMatchObject({
        originalLine: 1,
        originalColumn: source[1].indexOf(text),
        originalSource: expect.stringMatching(/src\/routes\.ts$/),
      })
    }
  })

  it('are looked for only in scripts that can be read', async () => {
    const markdown = "# Lazy routes\n\n`loadComponent: () => import('./a')`\n"
    const text = "const routes = [{ loadComponent: () => import('./a') }]"
    const root = project({
      ...FILES,
      'src/routes.md': markdown,
      'src/routes.sample': text,
      'src/macro.js': "export const macro = @@NAME@@ && { loadComponent: () => import('./a') }",
      'src/routes.ts': `import markdown from './routes.md'\nimport text from './routes.sample'
        import { macro } from './macro.js'
        export const routes = [markdown, text, typeof macro].map((path) => ({ path }))`,
    })
    await build(root, {
      build: { rolldownOptions: { moduleTypes: { '.sample': 'text' } } },
      // They stand after `angular()`, so it sees the files as they are on the disk.
      plugins: [
        {
          name: 'markdown',
          transform: (code, id) =>
            id.endsWith('.md') ? `export default ${JSON.stringify(code)}` : undefined,
        },
        { name: 'macro', transform: (code) => code.replace('@@NAME@@', 'true') },
      ],
    })
    const { lists } = JSON.parse(readFileSync(join(root, 'dist/browser/index.html'), 'utf-8')) as {
      lists: Lists
    }
    expect(lists.map(([path]) => path)).toEqual([markdown, text, 'object'])
  })

  it('are left as they are in the client', async () => {
    const root = project({ ...FILES, 'index.html': PAGE })
    await build(root)
    const dir = join(root, 'dist/browser')
    const text = readdirSync(dir, { recursive: true, encoding: 'utf-8' })
      .filter((path) => path.endsWith('.js'))
      .map((path) => readFileSync(join(dir, path), 'utf-8'))
      .join()
    expect(text).toContain('loadComponent')
    expect(text).not.toContain('entryName')
  })
})
