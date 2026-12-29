/**
 * `platformBrowserDynamic()` becomes `platformBrowser()` in an app that is compiled ahead of time,
 * and the package that brings `@angular/compiler` is not imported any more. What happens to each
 * form is what `replaceBootstrap` of @angular/build 22.3.1 does.
 */
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { createRequire, SourceMap } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { pathToFileURL } from 'node:url'

import { build, createServer, type DevEnvironment, type InlineConfig, type Rolldown } from 'vite'
import { afterAll, describe, expect, it } from 'vitest'
import { startVitest } from 'vitest/node'

import { angular, type PluginOptions } from '../vite-plugin/index.js'

const BROWSER = '@angular/platform-browser'
const DYNAMIC = '@angular/platform-browser-dynamic'
const CORE = dirname(createRequire(import.meta.url).resolve('@angular/core/package.json'))

const MAIN = `import { platformBrowserDynamic } from '${DYNAMIC}';
import { App } from './app';

/* 😀 */ export const app = platformBrowserDynamic([1]).bootstrapModule(App);
`

const roots: string[] = []
afterAll(() =>
  roots.forEach((root) => rmSync(root, { recursive: true, force: true, maxRetries: 5 })),
)

function createProject(files: Record<string, string>, compilerOptions = {}): string {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'bootstrap-')))
  roots.push(root)
  const platform = (name: string) =>
    `(providers) => ({ bootstrapModule: (module) => [${name}, providers, module.name] })`
  const all = {
    'package.json': JSON.stringify({ type: 'module' }),
    'tsconfig.json': JSON.stringify({ compilerOptions: { target: 'ES2022', ...compilerOptions } }),
    'index.html': '<script type="module" src="/src/main.ts"></script>',
    'src/app.ts': 'export class App {}\n',
    [`node_modules/${BROWSER}/package.json`]: JSON.stringify({ type: 'module', main: 'index.js' }),
    [`node_modules/${BROWSER}/index.js`]: `export const platformBrowser = ${platform("'browser'")};\n`,
    [`node_modules/${DYNAMIC}/package.json`]: JSON.stringify({ type: 'module', main: 'index.js' }),
    [`node_modules/${DYNAMIC}/index.js`]:
      `export const VERSION = 'dynamic';\n` +
      `export const platformBrowserDynamic = ${platform('VERSION')};\n`,
    ...files,
  }
  for (const [file, content] of Object.entries(all)) {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), content)
  }
  symlinkSync(CORE, join(root, 'node_modules/@angular/core'), 'junction')
  return root
}

async function buildApp(root: string, options: PluginOptions = {}, config: InlineConfig = {}) {
  const [{ output }] = (await build({
    ...config,
    root,
    configFile: false,
    logLevel: 'silent',
    plugins: [angular({ workspaceRoot: root, ...options })],
    build: {
      minify: false,
      sourcemap: true,
      lib: { entry: 'src/main.ts', formats: ['es'], fileName: 'out' },
      rolldownOptions: { external: /^@angular\// },
    },
  })) as Rolldown.RolldownOutput[]
  const chunks = output.filter((file) => file.type === 'chunk')
  return {
    ...chunks[0],
    /** The packages that any file of the app loads. */
    packages: chunks
      .flatMap((chunk) => [...chunk.imports, ...chunk.dynamicImports])
      .filter((id) => id.startsWith('@angular/'))
      .sort(),
    run: () => import(/* @vite-ignore */ pathToFileURL(join(root, 'dist/out.js')).href),
  }
}

/**
 * The packages that the dev server prebundles before the first request, and what its environments
 * call in `main.ts`.
 */
async function serveApp(root: string, options: PluginOptions = {}, config: InlineConfig = {}) {
  const server = await createServer({
    ...config,
    root,
    configFile: false,
    logLevel: 'silent',
    cacheDir: join(root, '.vite'),
    server: { middlewareMode: true, ws: false, watch: null },
    plugins: [angular({ workspaceRoot: root, ...options }), config.plugins],
  })
  try {
    const { client, ssr } = server.environments
    await client.depsOptimizer!.scanProcessing
    const { discovered, optimized } = client.depsOptimizer!.metadata
    const functionOf = async (environment: DevEnvironment) => {
      const { code } = (await environment.transformRequest('/src/main.ts'))!
      return /\bplatformBrowser(?:Dynamic)?\b/.exec(code)?.[0]
    }
    return {
      prebundled: Object.keys({ ...discovered, ...optimized }),
      client: await functionOf(client),
      ssr: await functionOf(ssr),
    }
  } finally {
    await server.close()
  }
}

describe.each([false, true])('platformBrowserDynamic, verbatimModuleSyntax: %s', (verbatim) => {
  const project = (main: string, files = {}) =>
    createProject({ 'src/main.ts': main, ...files }, { verbatimModuleSyntax: verbatim })

  it('is replaced, and its package not loaded', async () => {
    const { packages, run } = await buildApp(project(MAIN))
    expect(packages).toEqual([BROWSER])
    expect((await run()).app).toEqual(['browser', [1], 'App'])
  }, 60_000)

  it.each<[string, string, unknown, string[]]>([
    [
      'with another import of the package that is used',
      `import { platformBrowserDynamic, VERSION } from '${DYNAMIC}';
export const app = [VERSION, platformBrowserDynamic().bootstrapModule(class A {})[0]];`,
      ['dynamic', 'browser'],
      [BROWSER, DYNAMIC],
    ],
    [
      'with other imports of the package that are not',
      `import { platformBrowserDynamic, VERSION, type JitCompilerFactory } from '${DYNAMIC}';
export const app = platformBrowserDynamic().bootstrapModule(class A {})[0] as JitCompilerFactory;`,
      'browser',
      [BROWSER],
    ],
    [
      'with another use of the function, which stays',
      `import { platformBrowserDynamic } from '${DYNAMIC}';
export const app = [platformBrowserDynamic, () => platformBrowserDynamic()].map((platform) =>
  platform().bootstrapModule(class A {})[0]);`,
      ['dynamic', 'browser'],
      [BROWSER, DYNAMIC],
    ],
    [
      'from a file of the app',
      `import { platformBrowserDynamic } from './platform';
export const app = platformBrowserDynamic().bootstrapModule(class A {})[0];`,
      'browser',
      [BROWSER],
    ],
    [
      'as a function of the file itself',
      `const platformBrowserDynamic = (_: string[]): any => 'own';
export const app = platformBrowserDynamic(['b']).bootstrapModule(class A {});`,
      ['browser', ['b'], 'A'],
      [BROWSER],
    ],
    [
      'after a statement without a semicolon',
      `'use strict'
import { platformBrowserDynamic } from '${DYNAMIC}'
(() => { app = platformBrowserDynamic().bootstrapModule(class A {})[0] })()
export var app: unknown`,
      'browser',
      [BROWSER],
    ],
  ])(
    'is replaced %s',
    async (_, main, app, expected) => {
      const files = { 'src/platform.ts': `export { platformBrowserDynamic } from '${DYNAMIC}';` }
      const { packages, run } = await buildApp(project(main, files))
      expect(packages).toEqual(expected)
      expect((await run()).app).toEqual(app)
    },
    60_000,
  )

  it('is replaced in Vitest, but its package loaded, for libraries that need the compiler', async () => {
    const root = project(
      `import {
  platformBrowserDynamic,
} from '${DYNAMIC}';
import { library } from 'library';
export const app = [library, platformBrowserDynamic().bootstrapModule(class A {})[0]];`,
      {
        'src/main.check.ts': `import { app } from './main';
it('starts', ({ task }) => void (task.meta.app = app));`,
        [`node_modules/${DYNAMIC}/index.js`]:
          'globalThis.hasCompiler = true;\nexport const platformBrowserDynamic = undefined;\n',
        'node_modules/library/package.json': JSON.stringify({ type: 'module', main: 'index.js' }),
        'node_modules/library/index.js':
          "export const library = globalThis.hasCompiler ? 'compiled' : 'partial';\n",
      },
    )
    const vitest = await startVitest(
      'test',
      [],
      {
        root,
        config: false,
        include: ['src/*.check.ts'],
        globals: true,
        watch: false,
        reporters: [],
      },
      { plugins: [angular({ workspaceRoot: root })] },
    )
    const [file] = vitest.state.getFiles()
    await vitest.close()
    const errors = [file, ...file.tasks].flatMap((task) => task.result?.errors ?? [])
    expect(errors.map(({ message }) => message)).toEqual([])
    expect(file.tasks[0].meta).toMatchObject({ app: ['compiled', 'browser'] })
  }, 60_000)

  it.each([
    [
      'under another name',
      `import { platformBrowserDynamic as platform } from '${DYNAMIC}';
export const app = platform().bootstrapModule(class A {})[0];`,
    ],
    [
      'as a member',
      `import * as dynamic from '${DYNAMIC}';
export const app = dynamic.platformBrowserDynamic().bootstrapModule(class A {})[0];`,
    ],
    [
      'that is not called, or in a text',
      `import { platformBrowserDynamic } from '${DYNAMIC}';
const platform = platformBrowserDynamic; // platformBrowserDynamic()
export const app = platform(['platformBrowserDynamic()']).bootstrapModule(class A {})[0];`,
    ],
  ])(
    'stays %s',
    async (_, main) => {
      const { packages, run } = await buildApp(project(main))
      expect(packages).toEqual([DYNAMIC])
      expect((await run()).app).toBe('dynamic')
    },
    60_000,
  )
})

describe('platformBrowserDynamic', () => {
  it('is replaced in a file that `main.ts` loads', async () => {
    const root = createProject({
      'src/main.ts': "export const app = import('./bootstrap').then(({ app }) => app);",
      'src/bootstrap.ts': MAIN,
    })
    const { packages, run } = await buildApp(root)
    expect(packages).toEqual([BROWSER])
    expect(await (await run()).app).toEqual(['browser', [1], 'App'])
  }, 60_000)

  it('is replaced in a file with a component', async () => {
    const main = `import { Component } from '@angular/core';
import { platformBrowserDynamic } from '${DYNAMIC}';
@Component({ selector: 'app-root', template: 'app' })
export class App {}
export const app = () => platformBrowserDynamic().bootstrapModule(App);
`
    const { packages, code } = await buildApp(createProject({ 'src/main.ts': main }))
    expect(packages).toEqual(['@angular/core', BROWSER])
    expect(code).toContain('defineComponent')
  }, 60_000)

  it('keeps the source map', async () => {
    // On one line, all of it moves if the import does not keep its length.
    const main = MAIN.replaceAll('\n', ' ')
    const root = createProject({ 'src/main.ts': main })
    const { code } = await buildApp(root)
    const map = JSON.parse(readFileSync(join(root, 'dist/out.js.map'), 'utf-8'))
    const index = map.sources.findIndex((source: string) => source.endsWith('main.ts'))
    expect(map.sourcesContent[index]).toBe(main)
    const positionOf = (text: string, part: string) => {
      const lines = text.split('\n')
      const line = lines.findIndex((it) => it.includes(part))
      return [line, lines[line].indexOf(part)] as const
    }
    for (const part of ['[1]', 'bootstrapModule(']) {
      const { originalSource, originalLine, originalColumn } = new SourceMap(map).findEntry(
        ...positionOf(code, part),
      ) as Record<string, unknown>
      expect(originalSource).toMatch(/main\.ts$/)
      expect([originalLine, originalColumn]).toEqual(positionOf(main, part))
    }
  }, 60_000)

  it.each<PluginOptions>([
    { jit: true },
    { compilationMode: 'partial' },
    { linkerExclude: ['lib'] },
  ])(
    'stays with %o',
    async (options) => {
      const root = createProject({ 'src/main.ts': MAIN })
      mkdirSync(join(root, 'node_modules/@angular/compiler'))
      writeFileSync(join(root, 'node_modules/@angular/compiler/package.json'), '{}')
      const { packages } = await buildApp(root, options)
      expect(packages).toContain(DYNAMIC)
      expect(packages).not.toContain(BROWSER)
    },
    60_000,
  )

  const exclude = ['lib']
  it.each<[string, PluginOptions, InlineConfig]>([
    ['', {}, {}],
    [' with an empty `linkerExclude`', { linkerExclude: [] }, {}],
    [
      ' with an `optimizeDeps.exclude` that says what the plugin does',
      {},
      { optimizeDeps: { exclude: ['@angular/platform-server'] } },
    ],
  ])(
    'is replaced in dev%s, and the other package prebundled from the start',
    async (_, options, config) => {
      const root = createProject({ 'src/main.ts': MAIN })
      const { prebundled, client } = await serveApp(root, options, config)
      expect(prebundled).toContain(BROWSER)
      expect(prebundled).not.toContain(DYNAMIC)
      expect(client).toBe('platformBrowser')
    },
    60_000,
  )

  // Such a library may need the compiler.
  it.each<[string, PluginOptions, InlineConfig]>([
    ['`linkerExclude`', { linkerExclude: exclude }, {}],
    ['`optimizeDeps.exclude`', {}, { optimizeDeps: { exclude } }],
    [
      'the `optimizeDeps.exclude` that a later plugin sets for the environment',
      {},
      {
        plugins: [
          {
            name: 'later',
            enforce: 'post',
            configEnvironment: (name) =>
              name === 'client' ? { optimizeDeps: { exclude } } : undefined,
          },
        ],
      },
    ],
    [
      'the `optimizeDeps.exclude` that a later plugin adds to',
      {},
      {
        plugins: [
          {
            name: 'later',
            enforce: 'post',
            config: ({ optimizeDeps }) => void optimizeDeps!.exclude!.push(...exclude),
          },
        ],
      },
    ],
  ])(
    'stays in dev with a library in %s',
    async (_, options, config) => {
      const root = createProject({ 'src/main.ts': MAIN })
      const { prebundled, client } = await serveApp(root, options, config)
      expect(prebundled).toContain(DYNAMIC)
      expect(prebundled).not.toContain(BROWSER)
      expect(client).toBe('platformBrowserDynamic')
    },
    60_000,
  )

  it('goes by the `optimizeDeps.exclude` of the environment that loads the file', async () => {
    const serve = (name: string) =>
      serveApp(
        createProject({ 'src/main.ts': MAIN }),
        {},
        { environments: { [name]: { optimizeDeps: { exclude } } } },
      )
    expect(await serve('client')).toEqual({
      prebundled: expect.arrayContaining([DYNAMIC]),
      client: 'platformBrowserDynamic',
      ssr: 'platformBrowser',
    })
    expect(await serve('ssr')).toEqual({
      prebundled: expect.arrayContaining([BROWSER]),
      client: 'platformBrowser',
      ssr: 'platformBrowserDynamic',
    })
  }, 60_000)

  it('is replaced in a build with `optimizeDeps.exclude`, which links all libraries', async () => {
    const root = createProject({ 'src/main.ts': MAIN })
    const { packages } = await buildApp(root, {}, { optimizeDeps: { exclude } })
    expect(packages).toEqual([BROWSER])
  }, 60_000)
})
