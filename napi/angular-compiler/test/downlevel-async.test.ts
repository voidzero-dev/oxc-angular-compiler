import { spawnSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

import type { DevEnvironment, Plugin } from 'vite'
import { build, createServer, normalizePath, type Rolldown } from 'vite'
import { afterAll, describe, expect, it } from 'vitest'
import { startVitest } from 'vitest/node'

import { angular, type PluginOptions } from '../vite-plugin/index.js'

const fixtureRoot = join(dirname(fileURLToPath(import.meta.url)), 'fixtures/downlevel-async')

const SOURCE = `export class A {
  b = 1;
  async f() {
    for await (const x of this.xs()) await x;
  }
}
export const g = async () => 1;
`

const roots: string[] = []
afterAll(() =>
  roots.forEach((root) => rmSync(root, { recursive: true, force: true, maxRetries: 5 })),
)

function tempRoot(withZoneJs: boolean): string {
  // realpath.native: the dev server only serves files under the real root, and
  // Windows' temp dir can be an 8.3 short path (`RUNNER~1`).
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-downlevel-async-')))
  roots.push(root)
  if (withZoneJs) {
    const zone = join(root, 'node_modules/zone.js')
    mkdirSync(zone, { recursive: true })
    writeFileSync(join(zone, 'package.json'), '{"name":"zone.js","main":"zone.js"}')
    writeFileSync(join(zone, 'zone.js'), '')
  }
  return root
}

type DownlevelPlugin = Plugin & {
  config: (config: unknown, env: unknown) => any
  configResolved: (config: unknown) => void
  transform: { filter: { id: RegExp; code: RegExp }; handler: Function }
}

function downlevelPlugin(options: PluginOptions): DownlevelPlugin {
  return angular({ liveReload: false, sourceMap: false, ...options }).find(
    (candidate) => candidate.name === '@oxc-angular/vite-downlevel-async',
  ) as DownlevelPlugin
}

/** The plugin's transform result, through its filter, as Vite runs it. */
async function transformResult(
  options: PluginOptions,
  {
    root = tempRoot(false),
    ssr = false,
    id = '/src/a.ts',
    code = SOURCE,
    environment = undefined as unknown,
    warnings = [] as string[],
  } = {},
): Promise<{ code: string; map: unknown } | undefined> {
  const plugin = downlevelPlugin(options)
  plugin.config({ root }, { command: 'serve', mode: 'development' })
  plugin.configResolved({ root })
  const { filter, handler } = plugin.transform
  if (!filter.id.test(id) || !filter.code.test(code)) return undefined
  return handler.call(
    {
      environment,
      error(message: string) {
        throw new Error(message)
      },
      warn(message: string) {
        warnings.push(message)
      },
    },
    code,
    id,
    { ssr },
  )
}

async function transform(
  options: PluginOptions,
  input: Parameters<typeof transformResult>[1] = {},
): Promise<string | undefined> {
  return (await transformResult(options, input))?.code
}

/** Waits for an environment's dependency optimizer to write `dep`, and returns its file and id. */
async function optimizedDep(environment: DevEnvironment, dep: string) {
  const optimizer = environment.depsOptimizer!
  await optimizer.init()
  const deadline = Date.now() + 15_000
  while (optimizer.initState !== 'initialized') {
    if (Date.now() > deadline) throw new Error('the optimizer did not finish')
    await new Promise((resolve) => setTimeout(resolve, 20))
  }
  const info = optimizer.metadata.optimized[dep]!
  await info.processing
  return { file: info.file, id: optimizer.getOptimizedDepId(info), metadata: optimizer.metadata }
}

/** A package in the root's node_modules. */
function writePackage(root: string, name: string, pkg: object, files: Record<string, string>) {
  const dir = join(root, 'node_modules', name)
  mkdirSync(dir, { recursive: true })
  writeFileSync(join(dir, 'package.json'), JSON.stringify({ name, ...pkg }))
  for (const [file, code] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, file)), { recursive: true })
    writeFileSync(join(dir, file), code)
  }
}

/** Whether code parses as an ES module, to Node. */
function parsesAsModule(code: string): boolean {
  const file = join(tempRoot(false), 'check.mjs')
  writeFileSync(file, code)
  return spawnSync(process.execPath, ['--check', file]).status === 0
}

async function buildCode(root: string, main: string, options: PluginOptions = {}) {
  writeFileSync(join(root, 'main.js'), main)
  const output = (await build({
    root,
    configFile: false,
    logLevel: 'silent',
    plugins: [angular({ liveReload: false, ...options })],
    build: {
      write: false,
      minify: false,
      sourcemap: true,
      rolldownOptions: { input: join(root, 'main.js') },
    },
  })) as Rolldown.RolldownOutput
  return output.output.find((chunk) => chunk.type === 'chunk')!
}

/** Code without comment lines: Rolldown's module path comments contain the temp dir name, which has "async" in it. */
const withoutComments = (code: string) => code.replace(/^\s*\/\/.*$/gm, '')

const NATIVE = /\basync\b|\bawait\b/

/** An app with an async function in `src/main.ts` and an async dependency, `dep`. */
function appWithDep(withZoneJs: boolean): string {
  const root = tempRoot(withZoneJs)
  mkdirSync(join(root, 'src'))
  writeFileSync(join(root, 'src/main.ts'), 'export async function f() {\n  return await 1\n}\n')
  writePackage(
    root,
    'dep',
    { type: 'module', main: 'index.js' },
    { 'index.js': 'export const f = async () => await 1;\n' },
  )
  return root
}

/** Serves an app from `root`, which a config hook after the plugin's moves to `finalRoot`. */
async function serveMovedRoot(root: string, finalRoot: string, zoneless?: boolean) {
  const server = await createServer({
    root,
    configFile: false,
    logLevel: 'silent',
    server: { middlewareMode: true, ws: false },
    plugins: [
      angular({ liveReload: false, zoneless }),
      { name: 'move-root', enforce: 'post', config: () => ({ root: finalRoot }) },
    ],
    optimizeDeps: { include: ['dep'], noDiscovery: true, force: true },
  })
  try {
    // Vite writes the root with `/`, also on Windows.
    expect(server.config.root).toBe(normalizePath(finalRoot))
    const environment = server.environments.client
    const { file, id, metadata } = await optimizedDep(environment, 'dep')
    return {
      app: (await environment.transformRequest('/src/main.ts'))!.code,
      onDisk: withoutComments(readFileSync(file, 'utf-8')),
      served: withoutComments((await environment.transformRequest(id))!.code),
      configHash: metadata.configHash,
    }
  } finally {
    await server.close()
  }
}

const VLQ = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/'

/** The source and 1-based line a generated 1-based line and 0-based column map to. */
function originalLine(map: Rolldown.SourceMap, line: number, column: number) {
  const state = [0, 0, 0, 0]
  let found: { source: string; line: number } | undefined
  map.mappings.split(';').forEach((group, index) => {
    state[0] = 0
    for (const segment of group.split(',').filter(Boolean)) {
      const values: number[] = []
      let value = 0
      let shift = 0
      for (const char of segment) {
        const digit = VLQ.indexOf(char)
        value += (digit & 31) << shift
        if (digit & 32) {
          shift += 5
        } else {
          values.push(value & 1 ? -(value >>> 1) : value >>> 1)
          value = shift = 0
        }
      }
      state[0] += values[0]!
      if (values.length < 4) continue
      state[1] += values[1]!
      state[2] += values[2]!
      state[3] += values[3]!
      if (index === line - 1 && state[0] <= column) {
        found = { source: map.sources[state[1]]!, line: state[2] + 1 }
      }
    }
  })
  return found
}

describe('async downleveling for zone.js', () => {
  it('downlevels async functions, async generators and for await to generators', async () => {
    const code = await transform({ zoneless: false })
    expect(code).not.toMatch(/\basync\b|for await/)
    expect(code).toContain(
      'import _asyncToGenerator from "@oxc-project/runtime/helpers/asyncToGenerator"',
    )
  })

  it('only downlevels async: the class field of the already-stripped TypeScript stays a field', async () => {
    const code = await transform({ zoneless: false })
    expect(code).toMatch(/^\s*b = 1;/m)
    expect(code).not.toContain('this.b')
  })

  it('imports the helpers as a module in a file without import or export', async () => {
    const code = await transform({ zoneless: false }, { code: 'async function f() {}\nf();\n' })
    expect(code).toContain('import _asyncToGenerator from')
    expect(code).not.toContain('require(')
  })

  it('reports a downleveling error by its message', async () => {
    await expect(
      transform({ zoneless: false }, { id: '/src/a.js', code: 'async function f( {' }),
    ).rejects.toThrow('Expected `}` but found `EOF`')
  })

  it('downlevels before import analysis, so the dev server resolves the helper import', async () => {
    const root = tempRoot(false)
    mkdirSync(join(root, 'src'))
    writeFileSync(
      join(root, 'src/main.ts'),
      'export async function f(): Promise<number> {\n  return 1\n}\n',
    )
    const server = await createServer({
      root,
      configFile: false,
      logLevel: 'silent',
      server: { middlewareMode: true, ws: false },
      plugins: [angular({ zoneless: false, liveReload: false })],
    })
    try {
      const result = await server.transformRequest('/src/main.ts')
      expect(result?.code).toContain('_asyncToGenerator')
      expect(result?.code).not.toContain('from "@oxc-project/runtime')
    } finally {
      await server.close()
    }
  })

  it('leaves the client of Vite alone', async () => {
    const server = await createServer({
      root: tempRoot(false),
      configFile: false,
      logLevel: 'silent',
      server: { middlewareMode: true, ws: false },
      plugins: [angular({ zoneless: false, liveReload: false })],
    })
    try {
      const { code } = (await server.transformRequest('/@vite/client'))!
      expect(code).toMatch(/\basync\b/)
      expect(code).not.toContain('_asyncToGenerator')
    } finally {
      await server.close()
    }
  })

  it('downlevels dependencies too, as the Angular CLI does', async () => {
    const code = await transform(
      { zoneless: false },
      {
        id: '/app/node_modules/lib/fesm2022/lib.mjs?v=abc',
        code: 'export async function f() {}\n',
      },
    )
    expect(code).not.toMatch(/\basync\b/)
    expect(code).toContain('import _asyncToGenerator from')
  })

  it('gives a CommonJS dependency its helpers through require()', async () => {
    const code = await transform(
      { zoneless: false },
      { id: '/app/node_modules/lib/index.js', code: 'module.exports = async function f() {};\n' },
    )
    expect(code).not.toMatch(/\basync\b/)
    expect(code).toContain('require(')
    expect(code).not.toMatch(/^import /m)
  })

  it('leaves TypeScript in dependencies alone', async () => {
    const id = '/app/node_modules/lib/index.ts'
    expect(await transform({ zoneless: false }, { id })).toBeUndefined()
  })

  it('downlevels a dependency in a Vite build', async () => {
    const root = tempRoot(true)
    const lib = join(root, 'node_modules/lib')
    mkdirSync(lib, { recursive: true })
    writeFileSync(
      join(lib, 'package.json'),
      '{"name":"lib","type":"module","module":"index.mjs","sideEffects":false}',
    )
    writeFileSync(join(lib, 'index.mjs'), 'export async function load() {\n  return await 1\n}\n')
    writeFileSync(join(root, 'main.js'), "import { load } from 'lib'\nload().then(console.log)\n")
    const output = (await build({
      root,
      configFile: false,
      logLevel: 'silent',
      plugins: [angular({ liveReload: false })],
      build: { write: false, minify: false, rolldownOptions: { input: join(root, 'main.js') } },
    })) as Rolldown.RolldownOutput
    const code = output.output
      .map((chunk) => (chunk.type === 'chunk' ? chunk.code : ''))
      .join()
      // Rolldown's module path comments contain the temp dir name, which has "async" in it.
      .replace(/^\/\/ .*$/gm, '')

    expect(code).toContain('function load()')
    expect(code).not.toMatch(/\basync\b|\bawait\b/)
  })

  it('leaves an app module with a query alone', async () => {
    expect(await transform({ zoneless: false }, { id: '/src/a.ts?inline' })).toBeUndefined()
  })

  it('leaves .cjs alone in the app, and in dependencies served as they are', async () => {
    const code = 'module.exports = async () => await 1;\n'
    expect(await transform({ zoneless: false }, { id: '/src/a.cjs', code })).toBeUndefined()
    const environment = { mode: 'dev', config: { isBundled: false } }
    expect(
      await transform(
        { zoneless: false },
        { id: '/app/node_modules/x/index.cjs', code, environment },
      ),
    ).toBeUndefined()
  })

  it("leaves a dependency's classic worker alone", async () => {
    // The browser runs it as a script: an import of the helpers would not load.
    const code = 'self.onmessage = async () => { await 1 }\n'
    const environment = { mode: 'dev', config: { isBundled: false } }
    const transformWorker = (type: string) =>
      transform(
        { zoneless: false },
        { id: `/app/node_modules/x/worker.js?worker_file&type=${type}`, code, environment },
      )
    expect(await transformWorker('classic')).toBeUndefined()
    expect(await transformWorker('module')).toContain('_asyncToGenerator')
  })

  it('leaves a dependency whose only async is a word as it is', async () => {
    const result = await transformResult(
      { zoneless: false },
      {
        id: '/app/node_modules/rxjs/dist/esm/index.js',
        code: "import { async } from './scheduler/async';\nexport { async };\n",
      },
    )
    expect(result).toBeUndefined()
  })

  it("leaves the output of an optimizer that downleveled it, unless native async is left, and downlevels another environment's", async () => {
    const plugin = downlevelPlugin({ zoneless: false })
    const { plugins } = plugin.config({ root: tempRoot(false) }, { command: 'serve' }).optimizeDeps
      .rolldownOptions
    const environment = (optimizerPlugins: unknown[]) => ({
      mode: 'dev',
      config: {
        isBundled: false,
        optimizeDeps: { rolldownOptions: { plugins: optimizerPlugins } },
      },
      depsOptimizer: { isOptimizedDepFile: (id: string) => id.startsWith('/app/.cache/deps/') },
    })
    const warnings: string[] = []
    const run = (optimizerPlugins: unknown[], code: string) =>
      plugin.transform.handler.call(
        {
          environment: environment(optimizerPlugins),
          warn: (message: string) => warnings.push(message),
        },
        code,
        // A `cacheDir` outside node_modules.
        '/app/.cache/deps/dep.js?v=abc',
        {},
      )
    // Only the word async: not even parsed (it would warn that it does not parse).
    expect(await run([plugins], 'globalThis.async = {;\n')).toBeUndefined()
    expect(warnings).toEqual([])
    // Native async the optimizer left (TypeScript), and another environment's.
    for (const optimizerPlugins of [[plugins], []]) {
      const code = (await run(optimizerPlugins, 'globalThis.f = async () => await 1;\n'))?.code
      expect(code).toContain('import _asyncToGenerator from')
      expect(code).not.toMatch(/\basync\b|require\(/)
    }
  })

  it('downlevels prebundled dependencies in the dependency optimizer', async () => {
    const root = tempRoot(true)
    // Side effects only: no import or export.
    writePackage(
      root,
      'dep',
      { type: 'module', main: 'index.js' },
      { 'index.js': 'globalThis.f = async () => await 1;\n' },
    )
    // CommonJS that returns early at the top level.
    writePackage(
      root,
      'cjs',
      { main: 'index.js' },
      {
        'index.js':
          'module.exports = async () => await 1;\nif (globalThis.skip) return;\nmodule.exports.ready = true;\n',
      },
    )
    writeFileSync(join(root, 'main.js'), "import 'dep'\n")
    const serve = async (zoneless: boolean | undefined) => {
      const server = await createServer({
        root,
        configFile: false,
        logLevel: 'silent',
        server: { middlewareMode: true, ws: false },
        plugins: [angular({ liveReload: false, zoneless })],
        optimizeDeps: { include: ['dep', 'cjs'], noDiscovery: true, force: true },
      })
      try {
        const environment = server.environments.client
        const { file, id, metadata } = await optimizedDep(environment, 'dep')
        return {
          onDisk: withoutComments(readFileSync(file, 'utf-8')),
          cjs: withoutComments(
            readFileSync((await optimizedDep(environment, 'cjs')).file, 'utf-8'),
          ),
          served: withoutComments((await environment.transformRequest(id))!.code),
          configHash: metadata.configHash,
        }
      } finally {
        await server.close()
      }
    }
    const zone = await serve(undefined)
    expect(zone.onDisk).toContain('function _asyncToGenerator(')
    expect(zone.onDisk).not.toMatch(/\basync\b|require\(/)
    expect(zone.served).toContain('function _asyncToGenerator(')
    expect(zone.served).not.toMatch(/\basync\b|require\(/)
    expect(zone.cjs).toContain('function _asyncToGenerator(')
    expect(zone.cjs).toContain('ready = true')
    expect(zone.cjs).not.toMatch(/\basync\b|\bawait\b/)

    const zoneless = await serve(true)
    expect(zoneless.onDisk).toMatch(/\basync\b/)
    // The optimizer plugin's name is in the deps hash: switching re-optimizes.
    expect(zoneless.configHash).not.toBe(zone.configHash)
  }, 30_000)

  it('names the optimizer plugin after what it does, from the resolved root', () => {
    const names = (options: PluginOptions, root = tempRoot(false), resolvedRoot = root) => {
      const plugin = downlevelPlugin(options)
      const { plugins } = plugin.config({ root }, { command: 'serve' }).optimizeDeps.rolldownOptions
      plugin.configResolved({ root: resolvedRoot })
      return plugins.map((optimizerPlugin: Plugin) => optimizerPlugin.name)
    }
    expect(names({ zoneless: false })).toEqual(['@oxc-angular/async-downlevel'])
    expect(names({ zoneless: false, sourceMap: true })).toEqual([
      '@oxc-angular/async-downlevel+map',
    ])
    expect(names({ zoneless: true })).toEqual(['@oxc-angular/async-downlevel@zoneless'])
    expect(names({}, tempRoot(false), tempRoot(true))).toEqual(['@oxc-angular/async-downlevel'])
    expect(names({}, tempRoot(true), tempRoot(false))).toEqual([
      '@oxc-angular/async-downlevel@zoneless',
    ])
  })

  it('downlevels a prebundled TypeScript dependency, which the optimizer leaves native', async () => {
    const root = tempRoot(true)
    writePackage(
      root,
      'tsdep',
      { type: 'module', main: 'src/index.ts' },
      {
        'src/index.ts':
          "import { js } from '../js.mjs'\nexport async function load(): Promise<number> {\n  return await js()\n}\n",
        // Downleveled by the optimizer, so the chunk already has a helper.
        'js.mjs': 'export async function js() {\n  return 1\n}\n',
      },
    )
    const server = await createServer({
      root,
      configFile: false,
      logLevel: 'silent',
      server: { middlewareMode: true, ws: false },
      plugins: [angular({ liveReload: false })],
      optimizeDeps: { include: ['tsdep'], noDiscovery: true, force: true },
    })
    try {
      const environment = server.environments.client
      const { file, id } = await optimizedDep(environment, 'tsdep')
      expect(withoutComments(readFileSync(file, 'utf-8'))).toMatch(/\basync function load\b/)
      const served = (await environment.transformRequest(id))!.code
      expect(withoutComments(served)).not.toMatch(/\basync\b|\bawait\b/)
      expect(served).toMatch(/^import _asyncToGenerator\d* from /m)
      // The new helper import does not clash with the helper already inlined.
      expect(parsesAsModule(served)).toBe(true)
    } finally {
      await server.close()
    }
  }, 30_000)

  it('downlevels the app and prebundled dependencies when a later config hook moves the root to a zone.js app', async () => {
    const [zoneRoot, zonelessRoot] = [appWithDep(true), appWithDep(false)]
    const served = await serveMovedRoot(zonelessRoot, zoneRoot)
    expect(served.app).toContain('_asyncToGenerator')
    expect(served.app).not.toMatch(NATIVE)
    expect(served.onDisk).toContain('function _asyncToGenerator(')
    expect(served.onDisk).not.toMatch(NATIVE)
    expect(served.served).not.toMatch(NATIVE)
    // The deps hash is the zone.js one, not the zoneless one.
    const zone = await serveMovedRoot(zonelessRoot, zoneRoot, false)
    const zoneless = await serveMovedRoot(zonelessRoot, zoneRoot, true)
    expect(served.configHash).toBe(zone.configHash)
    expect(served.configHash).not.toBe(zoneless.configHash)
  }, 30_000)

  it('keeps async native when a later config hook moves the root to a zoneless app', async () => {
    const [zoneRoot, zonelessRoot] = [appWithDep(true), appWithDep(false)]
    const served = await serveMovedRoot(zoneRoot, zonelessRoot)
    expect(served.app).toMatch(/\basync function f\b/)
    expect(served.app).not.toContain('_asyncToGenerator')
    expect(served.onDisk).toMatch(/\basync\b/)
    expect(served.served).toMatch(/\basync\b/)
    const zone = await serveMovedRoot(zoneRoot, zonelessRoot, false)
    const zoneless = await serveMovedRoot(zoneRoot, zonelessRoot, true)
    expect(served.configHash).toBe(zoneless.configHash)
    expect(served.configHash).not.toBe(zone.configHash)
  }, 30_000)

  it('imports the helpers of a dependency served as it is in dev, though it has no import or export', async () => {
    const root = tempRoot(true)
    writePackage(
      root,
      'plain',
      { main: 'index.js' },
      { 'index.js': 'globalThis.f = async () => await 1;\n' },
    )
    const server = await createServer({
      root,
      configFile: false,
      logLevel: 'silent',
      server: { middlewareMode: true, ws: false },
      plugins: [angular({ liveReload: false })],
      optimizeDeps: { noDiscovery: true },
    })
    try {
      const code = (await server.transformRequest('/node_modules/plain/index.js'))!.code
      expect(code).toContain('_asyncToGenerator')
      expect(code).toMatch(/^import _asyncToGenerator from /m)
      expect(code).not.toMatch(/\basync\b|require\(/)
    } finally {
      await server.close()
    }
  })

  it('builds a CommonJS dependency that returns early at the top level, downleveled', async () => {
    const root = tempRoot(true)
    writePackage(
      root,
      'cjs',
      { main: 'index.js' },
      {
        'index.js':
          'exports.load = async () => await 1;\nif (typeof window === "undefined") return;\nexports.ready = true;\n',
      },
    )
    const chunk = await buildCode(root, "import { load } from 'cjs'\nload().then(console.log)\n")
    const code = withoutComments(chunk.code)
    expect(code).toContain('_asyncToGenerator')
    expect(code).not.toMatch(/\basync\b|\bawait\b/)
  })

  it('gives a dependency without import or export in a "type": "module" package ES helpers', async () => {
    const root = tempRoot(true)
    const id = join(root, 'node_modules/esm/index.js')
    writePackage(root, 'esm', { type: 'module' }, { 'index.js': '' })
    const environment = { mode: 'build', config: { isBundled: true } }
    const code = await transform(
      { zoneless: false },
      { id, code: 'globalThis.f = async () => await 1;\n', environment },
    )
    expect(code).toContain('import _asyncToGenerator from')
    expect(code).not.toContain('require(')
    // Rolldown keeps it an ES module: no CommonJS wrapper.
    writePackage(
      root,
      'esm',
      { type: 'module', main: 'index.js' },
      {
        'index.js': 'globalThis.f = async () => await 1;\n',
      },
    )
    const built = withoutComments((await buildCode(root, "import 'esm'\nglobalThis.f()\n")).code)
    expect(built).toContain('_asyncToGenerator')
    expect(built).not.toMatch(/\basync\b|__commonJS/)
  })

  it('downlevels a .cjs dependency in a build', async () => {
    const root = tempRoot(true)
    writePackage(
      root,
      'cjs',
      { main: 'index.cjs' },
      { 'index.cjs': 'exports.load = async () => await 1;\n' },
    )
    const chunk = await buildCode(root, "import { load } from 'cjs'\nload().then(console.log)\n")
    const code = withoutComments(chunk.code)
    expect(code).toContain('_asyncToGenerator')
    expect(code).not.toMatch(/\basync\b|\bawait\b/)
  })

  it('leaves a dependency that does not parse native, with a warning', async () => {
    const warnings: string[] = []
    const plugin = downlevelPlugin({ zoneless: false })
    plugin.config({ root: tempRoot(false) }, { command: 'build' })
    const id = '/app/node_modules/lib/index.mjs'
    const run = () =>
      plugin.transform.handler.call(
        { warn: (message: string) => warnings.push(message) },
        'export async function f( {',
        id,
        {},
      )
    expect(await run()).toBeUndefined()
    expect(await run()).toBeUndefined()
    expect(warnings).toHaveLength(1)
    expect(warnings[0]).toContain(id)
  })

  it('maps a downleveled dependency back to its lines', async () => {
    const root = tempRoot(true)
    writePackage(
      root,
      'lib',
      { type: 'module', module: 'index.mjs' },
      { 'index.mjs': "export async function load() {\n  await 1\n  return 'MARKER'\n}\n" },
    )
    const chunk = await buildCode(root, "import { load } from 'lib'\nload().then(console.log)\n")
    const lines = chunk.code.split('\n')
    const line = lines.findIndex((text) => text.includes('MARKER'))
    expect(line).toBeGreaterThan(-1)
    const position = originalLine(chunk.map!, line + 1, lines[line]!.indexOf('MARKER') - 1)
    expect(position?.source).toMatch(/node_modules\/lib\/index\.mjs$/)
    expect(position?.line).toBe(3)
  })

  it('leaves a downleveled dependency unmapped when the plugin makes no source maps', async () => {
    const root = tempRoot(true)
    writePackage(
      root,
      'lib',
      { type: 'module', module: 'index.mjs' },
      { 'index.mjs': "export async function load() {\n  await 1\n  return 'MARKER'\n}\n" },
    )
    const chunk = await buildCode(root, "import { load } from 'lib'\nload().then(console.log)\n", {
      sourceMap: false,
    })
    const lines = chunk.code.split('\n')
    const line = lines.findIndex((text) => text.includes('MARKER'))
    expect(line).toBeGreaterThan(-1)
    // Not a wrong line: the reprinted code has no map back to its source.
    expect(originalLine(chunk.map!, line + 1, lines[line]!.indexOf('MARKER') - 1)).toBeUndefined()
  })

  it('keeps async native when zoneless', async () => {
    expect(await transform({ zoneless: true })).toBeUndefined()
  })

  it('downlevels server (SSR) transforms, too', async () => {
    // As the CLI: `polyfills.server.mjs` loads `zone.js/node`, and esbuild gets
    // the same `supported: { 'async-await': false }` for `main.server.mjs`.
    expect(await transform({ zoneless: false }, { ssr: true })).toContain('_asyncToGenerator')

    // The dev server finds the helper, also when the app has no such package.
    const root = appWithDep(true)
    const server = await createServer({
      root,
      configFile: false,
      logLevel: 'silent',
      server: { middlewareMode: true, ws: false },
      plugins: [angular({ liveReload: false })],
      ssr: { noExternal: ['dep'] },
    })
    try {
      writeFileSync(
        join(root, 'src/all.ts'),
        "import { f as dep } from 'dep'\nimport { f } from './main'\nexport { f, dep }\n",
      )
      const { f, dep } = await server.ssrLoadModule('/src/all.ts')
      expect([await f(), await dep()]).toEqual([1, 1])
      for (const fn of [f, dep]) expect(String(fn)).not.toMatch(NATIVE)
    } finally {
      await server.close()
    }
  })

  it('defaults to downleveling when zone.js resolves from the root, and to native otherwise', async () => {
    expect(await transform({}, { root: tempRoot(true) })).toContain('_asyncToGenerator')
    expect(await transform({}, { root: tempRoot(false) })).toBeUndefined()
  })

  it.each([
    ['like client code', './client-environment.ts'],
    ['like server code', 'node'],
  ])(
    'runs after Vitest hoists vi.mock, so an async mock factory still finds its helper, in tests %s',
    async (_, environment) => {
      const vitest = await startVitest(
        'test',
        [],
        {
          root: fixtureRoot,
          config: false,
          include: ['*.check.ts'],
          environment,
          watch: false,
          reporters: [],
        },
        { plugins: [angular({ zoneless: false, liveReload: false })] },
      )
      const files = vitest.state.getFiles()
      await vitest.close()
      const errors = files.flatMap((file) => [
        ...(file.result?.errors ?? []),
        ...file.tasks.flatMap((task) => task.result?.errors ?? []),
      ])
      expect(errors.map((error) => error.message)).toEqual([])
      expect(files.map((file) => file.result?.state)).toEqual(['pass'])
    },
    60_000,
  )
})
