import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { SourceMap, type SourceMapping } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { build, normalizePath, resolveConfig, type InlineConfig, type Rolldown } from 'vite'
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest'

import { buildOptimizerPlugin } from '../vite-plugin/angular-build-optimizer-plugin.js'
import { serverEnvironmentPlugin } from '../vite-plugin/angular-server-plugin.js'
import { angular, type PluginOptions } from '../vite-plugin/index.js'

let root: string

// `packageJson`, when given, is written as is and `sideEffects` is not used.
function writePackage(
  name: string,
  sideEffects: unknown,
  files: Record<string, string>,
  packageJson = JSON.stringify({ name, sideEffects }),
) {
  const dir = join(root, 'node_modules', name)
  mkdirSync(dir, { recursive: true })
  writeFileSync(join(dir, 'package.json'), packageJson)
  for (const [file, code] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, file)), { recursive: true })
    writeFileSync(join(dir, file), code)
  }
}

function createPlugin() {
  const plugin = buildOptimizerPlugin({ jit: false, sourcemap: false, thirdPartySourcemaps: false })
  ;(plugin as any).config({ mode: 'production' })
  return plugin
}

async function optimize(file: string, plugin = createPlugin()) {
  // Vite passes forward-slash ids to transform hooks, also on Windows.
  const id = normalizePath(join(root, 'node_modules', file))
  const code = readFileSync(id, 'utf-8')
  // Nothing is returned for a file the optimizer does not change.
  const result = await (plugin as any).transform.handler.call({}, code, id)
  return (result?.code ?? code) as string
}

const ZONE = `var Zone2 = loadZone();
patchCommon(Zone2);
`
const PUBLISH_FACADE = `publishFacade(_global);
`
const TOKEN = `const TOKEN = new InjectionToken('TOKEN');
const VERSION = new Version('22.0.0');
`
// `TOKEN` in a file that may have side effects. `new InjectionToken()` has none in any file.
const ONLY_TOKEN_MARKED = `const TOKEN = /* @__PURE__ */ new InjectionToken('TOKEN');
const VERSION = new Version('22.0.0');
`
const STATIC_MEMBERS = `let Service = class Service {};
Service.ɵfac = function Service_Factory(t) { return new (t || Service)(); };
export { Service };
`

beforeAll(() => {
  root = realpathSync.native(mkdtempSync(join(tmpdir(), 'build-optimizer-test-')))
  writePackage('zone.js', undefined, { 'fesm2015/zone.js': ZONE })
  writePackage('@angular/core', false, { 'fesm2022/core.mjs': TOKEN })
  writePackage('@angular/build', undefined, { 'fesm2022/build.mjs': TOKEN })
  writePackage('@angular/upgrade', true, { 'fesm2022/upgrade.mjs': TOKEN })
  writePackage('@angular/compiler', ['./fesm2022/compiler.mjs'], {
    'fesm2022/compiler.mjs': PUBLISH_FACADE,
    'fesm2022/other.mjs': TOKEN,
  })
  writePackage('@angular/localize', ['*.mjs'], { 'fesm2022/localize.mjs': PUBLISH_FACADE })
  writePackage('@angular/animations', [], { 'fesm2022/animations.mjs': TOKEN })
  writePackage('@angular/mixed', [false, './fesm2022/kept.mjs'], {
    'fesm2022/mixed.mjs': TOKEN,
    'fesm2022/kept.mjs': PUBLISH_FACADE,
  })
  writePackage('@ngrx/store', false, { 'fesm2022/ngrx-store.mjs': TOKEN })
  writePackage('side-effectful', true, { 'fesm2022/side-effectful.mjs': STATIC_MEMBERS })
  writePackage(
    '@angular/bom',
    undefined,
    { 'fesm2022/bom.mjs': TOKEN },
    `\uFEFF${JSON.stringify({ sideEffects: false })}`,
  )
  writePackage(
    '@angular/broken',
    undefined,
    { 'fesm2022/broken.mjs': TOKEN + STATIC_MEMBERS },
    '{ "sideEffects": false, }',
  )
})

afterAll(() => {
  rmSync(root, { recursive: true, force: true, maxRetries: 5 })
})

describe('build optimizer: source maps', () => {
  const code = 'class A {}\nA.ɵfac = function A_Factory() { return new A(); };\nexport { A };\n'
  const run = async (id: string) => {
    const plugin = buildOptimizerPlugin({
      jit: false,
      sourcemap: true,
      thirdPartySourcemaps: false,
    })
    ;(plugin as any).config({ mode: 'production' })
    return (await (plugin as any).transform.handler.call({}, code, id)).map
  }

  it('maps a workspace library FESM, not a node_modules one without thirdPartySourcemaps', async () => {
    const local = '/repo/libs/ui/dist/fesm2022/ui.mjs'
    expect(JSON.parse(await run(local)).sources).toEqual([local])
    expect(await run('/repo/node_modules/ui/fesm2022/ui.mjs')).toBeNull()
  })
})

describe('build optimizer: which files', () => {
  // As in the Angular CLI, whose loader optimizes every script of the bundle.
  it('optimizes application code and libraries of any layout', async () => {
    const lib = (unused: string) => `import * as i0 from '@angular/core';
import { InjectionToken } from '@angular/core';
export const TOKEN_${unused} = new InjectionToken('${unused}');
export class Service_${unused} {}
Service_${unused}.ɵfac = () => new Service_${unused}();
Service_${unused}.ctorParameters = () => [{ type: i0.Injector }];
(() => { i0.ɵsetClassMetadata(Service_${unused}, [], null, null); })();
`
    writePackage('fesm2022-less', undefined, { 'dist/index.js': lib('UnusedLib') })
    writePackage('plain', undefined, { 'index.js': 'globalThis.plain = unusedCall();\n' })
    writePackage('@angular/plain', false, { 'index.js': 'export const p = angularCall();\n' })
    const file = (name: string, code: string) => writeFileSync(join(root, name), code)
    file(
      'main.ts',
      `import 'plain';
import '@angular/plain';
import { used } from './tokens';
import 'fesm2022-less/dist/index.js';
globalThis.used = used;
`,
    )
    file(
      'tokens.ts',
      `import { InjectionToken } from '@angular/core';
export const unused = new InjectionToken<string>('UnusedToken', { factory: () => '' });
export const used: string = 'used';
export enum UnusedEnum { InjectionToken = 1 }
`,
    )

    const optimizer = createPlugin() as any
    const seen: string[] = []
    const { handler } = optimizer.transform
    optimizer.transform.handler = function (code: string, id: string) {
      seen.push(normalizePath(id).slice(normalizePath(root).length + 1))
      return handler.call(this, code, id)
    }
    const result = (await build({
      root,
      configFile: false,
      logLevel: 'silent',
      mode: 'production',
      plugins: [optimizer],
      build: {
        write: false,
        minify: false,
        lib: { entry: join(root, 'main.ts'), formats: ['es'] },
        rolldownOptions: { external: ['@angular/core'], treeshake: { moduleSideEffects: true } },
      },
    })) as Rolldown.RolldownOutput[]
    const { code } = [result].flat()[0]!.output[0]!

    expect(code).toContain('unusedCall()')
    expect(code).toContain('globalThis.used = ')
    for (const unused of ['UnusedLib', 'UnusedToken', 'UnusedEnum', 'angularCall']) {
      expect(code).not.toContain(unused)
    }
    // `main.ts` and `plain` have nothing for it.
    expect(seen.sort()).toEqual([
      'node_modules/@angular/plain/index.js',
      'node_modules/fesm2022-less/dist/index.js',
      'tokens.ts',
    ])
  })

  it('returns nothing for code it does not change, to keep its source map', async () => {
    const plugin = createPlugin()
    const run = (code: string) => (plugin as any).transform.handler.call({}, code, '/repo/a.ts')
    expect(await run('export const decorators = []; foo();')).toBeUndefined()
    expect((await run('new InjectionToken("a");')).code).toBe(
      '/* @__PURE__ */ new InjectionToken("a");',
    )
  })

  it('leaves JIT builds alone, which read the metadata it removes', async () => {
    const plugin = buildOptimizerPlugin({
      jit: true,
      sourcemap: false,
      thirdPartySourcemaps: false,
    })
    ;(plugin as any).config({ mode: 'production' })
    expect(await (plugin as any).transform.handler.call({}, STATIC_MEMBERS, '/a.js')).toBe(
      undefined,
    )
  })

  it('wraps classes with __decorate calls in packages without side effects', async () => {
    const code = `let Store = class Store {};
Store = __decorate([Injectable()], Store);
export { Store };
`
    writePackage('decorated', undefined, { 'index.js': code })
    writePackage('decorated-pure', false, { 'index.js': code })
    expect(await optimize('decorated/index.js')).toBe(code)
    expect(await optimize('decorated-pure/index.js')).toContain(
      'let Store = /* @__PURE__ */ (() => {',
    )
  })
})

describe('build optimizer: package sideEffects', () => {
  it('keeps top-level calls of zone.js, which is not an @angular package', async () => {
    const code = await optimize('zone.js/fesm2015/zone.js')

    expect(code).not.toContain('__PURE__')
    expect(code).toContain('patchCommon(Zone2)')
  })

  it('marks top-level calls pure in a side-effect-free @angular package', async () => {
    const code = await optimize('@angular/core/fesm2022/core.mjs')

    expect(code).toContain("/* @__PURE__ */ new InjectionToken('TOKEN')")
    expect(code).toContain("/* @__PURE__ */ new Version('22.0.0')")
  })

  it('keeps top-level calls of a file listed in the sideEffects array', async () => {
    const code = await optimize('@angular/compiler/fesm2022/compiler.mjs')

    expect(code).not.toContain('__PURE__')
  })

  it('marks top-level calls pure in a file not listed in the sideEffects array', async () => {
    const code = await optimize('@angular/compiler/fesm2022/other.mjs')

    expect(code).toContain("/* @__PURE__ */ new InjectionToken('TOKEN')")
  })

  it('matches a sideEffects pattern without a slash in any directory', async () => {
    const code = await optimize('@angular/localize/fesm2022/localize.mjs')

    expect(code).not.toContain('__PURE__')
  })

  it('treats an empty sideEffects array as side-effect-free', async () => {
    const code = await optimize('@angular/animations/fesm2022/animations.mjs')

    expect(code).toContain("/* @__PURE__ */ new InjectionToken('TOKEN')")
  })

  it('only marks all top-level calls pure in @angular packages, like the Angular CLI', async () => {
    const code = await optimize('@ngrx/store/fesm2022/ngrx-store.mjs')

    expect(code).toBe(ONLY_TOKEN_MARKED)
  })

  it('still wraps static members of packages with side effects', async () => {
    const code = await optimize('side-effectful/fesm2022/side-effectful.mjs')

    expect(code).toMatch(/let Service = \/\*\s*[@#]__PURE__\s*\*\/ \(\(\) => \{/)
  })

  it('keeps top-level calls of an @angular package without a sideEffects field', async () => {
    const code = await optimize('@angular/build/fesm2022/build.mjs')

    expect(code).toBe(ONLY_TOKEN_MARKED)
  })

  it('keeps top-level calls of an @angular package with sideEffects: true', async () => {
    const code = await optimize('@angular/upgrade/fesm2022/upgrade.mjs')

    expect(code).toBe(ONLY_TOKEN_MARKED)
  })

  it('ignores sideEffects array entries that are not strings', async () => {
    const code = await optimize('@angular/mixed/fesm2022/mixed.mjs')

    expect(code).toContain("/* @__PURE__ */ new InjectionToken('TOKEN')")
    expect(await optimize('@angular/mixed/fesm2022/kept.mjs')).not.toContain('__PURE__')
  })

  it('reads a package.json that starts with a BOM', async () => {
    const code = await optimize('@angular/bom/fesm2022/bom.mjs')

    expect(code).toContain("/* @__PURE__ */ new InjectionToken('TOKEN')")
  })

  it('treats an invalid package.json as having side effects and still runs the other passes', async () => {
    const code = await optimize('@angular/broken/fesm2022/broken.mjs')

    expect(code).toContain("const VERSION = new Version('22.0.0')")
    expect(code).toMatch(/let Service = \/\*\s*[@#]__PURE__\s*\*\/ \(\(\) => \{/)
  })

  it('keeps each package and file separate when one plugin handles many files', async () => {
    const plugin = createPlugin()

    expect(await optimize('@angular/core/fesm2022/core.mjs', plugin)).toContain('__PURE__')
    expect(await optimize('@angular/compiler/fesm2022/compiler.mjs', plugin)).not.toContain(
      '__PURE__',
    )
    expect(await optimize('@angular/compiler/fesm2022/other.mjs', plugin)).toContain('__PURE__')
    expect(await optimize('@angular/build/fesm2022/build.mjs', plugin)).toBe(ONLY_TOKEN_MARKED)
  })
})

describe('build optimizer: source maps', () => {
  // The code of a package after a class that the optimizer wraps.
  const files = {
    'fesm2022/lib.mjs': `${STATIC_MEMBERS}export function after() {
  console.log('after');
}
`,
  }

  async function buildMap(sourceMap: PluginOptions['sourceMap']) {
    writePackage('@angular/with-map', false, files)
    writeFileSync(
      join(root, 'main.ts'),
      "import { after, Service } from '@angular/with-map/fesm2022/lib.mjs';\nafter();\nnew Service();\n",
    )
    const { output } = (await build({
      root,
      configFile: false,
      logLevel: 'silent',
      mode: 'production',
      plugins: [angular({ workspaceRoot: root, zoneless: true, sourceMap })],
      build: {
        write: false,
        minify: false,
        sourcemap: true,
        rolldownOptions: { input: join(root, 'main.ts') },
      },
    })) as Rolldown.RolldownOutput
    const { code, map } = output[0]
    expect(code).toContain('/* @__PURE__ */')
    const at = code.indexOf('console.log(') + 'console.'.length
    const line = code.slice(0, at).split('\n').length - 1
    const column = at - (code.lastIndexOf('\n', at) + 1)
    const entry = new SourceMap(map as never).findEntry(line, column) as SourceMapping
    return files['fesm2022/lib.mjs'].split('\n')[entry.originalLine]!.slice(entry.originalColumn)
  }

  it('leads to the code of a package with `sourceMap.vendor`', async () => {
    expect(await buildMap({ vendor: true })).toBe("log('after');")
  })
})

describe('build optimizer: ngServerMode', () => {
  function resolveBuildConfig(config: InlineConfig, mode = 'production') {
    return resolveConfig(
      {
        configFile: false,
        logLevel: 'silent',
        mode,
        plugins: [
          serverEnvironmentPlugin({ partial: false }),
          buildOptimizerPlugin({ jit: false, sourcemap: false, thirdPartySourcemaps: false }),
        ],
        ...config,
      },
      'build',
    )
  }

  // The `ngServerMode` each environment of the resolved build config defines.
  async function ngServerModes(config: InlineConfig, mode?: string) {
    const resolved = await resolveBuildConfig(config, mode)
    return Object.fromEntries(
      Object.entries(resolved.environments).map(([name, env]) => [name, env.define?.ngServerMode]),
    )
  }

  it('defines it per environment when one config builds the client and the server', async () => {
    expect(
      await ngServerModes({ environments: { client: {}, ssr: {}, edge: { consumer: 'server' } } }),
    ).toEqual({ client: 'false', ssr: 'true', edge: 'true' })
  })

  it('defines it as true for a separate `vite build --ssr`', async () => {
    expect(await ngServerModes({ build: { ssr: 'src/server.ts' } })).toMatchObject({ ssr: 'true' })
  })

  afterEach(() => {
    vi.unstubAllEnvs()
  })

  it('only defines it in server environments outside production', async () => {
    // The plugin also treats `NODE_ENV=production` as production.
    vi.stubEnv('NODE_ENV', 'development')
    expect(await ngServerModes({ environments: { client: {}, ssr: {} } }, 'development')).toEqual({
      client: undefined,
      ssr: 'true',
    })
  })

  it('keeps that of the user with the NODE_ENV of an .env file', async () => {
    const dir = join(root, 'server-mode')
    mkdirSync(dir)
    writeFileSync(join(dir, '.env.development'), 'NODE_ENV=development')
    const modes = (define?: InlineConfig['define']) => {
      // Vite sets both.
      vi.stubEnv('NODE_ENV', undefined)
      vi.stubEnv('VITE_USER_NODE_ENV', undefined)
      const environments = { client: {}, ssr: {} }
      return ngServerModes({ root: dir, environments, define }, 'development')
    }
    expect(await modes({ ngServerMode: 'false' })).toEqual({ client: 'false', ssr: 'true' })
    expect(await modes()).toEqual({ client: undefined, ssr: 'true' })
  })

  it('leaves it out of the defines all environments share', async () => {
    const resolved = await resolveBuildConfig({})
    expect(resolved.define).not.toHaveProperty('ngServerMode')
    expect(resolved.oxc && resolved.oxc.define).not.toHaveProperty('ngServerMode')
  })
})

describe('build optimizer: ngDevMode, ngJitMode and ngI18nClosureMode', () => {
  let project: string
  beforeAll(() => {
    project = join(root, 'defines')
    mkdirSync(project)
    writeFileSync(
      join(project, 'main.js'),
      'globalThis.a = [ngDevMode, ngJitMode, ngI18nClosureMode, import.meta.env.DEV]',
    )
    writeFileSync(join(project, '.env.development'), 'NODE_ENV=development')
  })
  afterEach(() => {
    vi.unstubAllEnvs()
  })

  /** What a build makes of the four values in `main.js`. */
  async function values(config: InlineConfig = {}, options: PluginOptions = {}, nodeEnv?: string) {
    vi.stubEnv('NODE_ENV', nodeEnv)
    // Vite has the NODE_ENV of an .env file here.
    vi.stubEnv('VITE_USER_NODE_ENV', undefined)
    const { output } = (await build({
      root: project,
      configFile: false,
      logLevel: 'silent',
      plugins: [angular({ zoneless: true, ...options })],
      build: { write: false, minify: false, rolldownOptions: { input: join(project, 'main.js') } },
      ...config,
    })) as Rolldown.RolldownOutput
    return /globalThis\.a = \[([^\]]*)\]/
      .exec(output[0].code)![1]!
      .split(',')
      .map((value) => value.trim())
  }

  it('takes them from the config when it has them', async () => {
    expect(await values()).toEqual(['false', 'false', 'false', 'false'])
    expect(await values({}, { jit: true })).toEqual(['false', 'true', 'false', 'false'])
    // For an app that compiles templates at run time.
    expect(await values({ define: { ngJitMode: 'true' } })).toEqual([
      'false',
      'true',
      'false',
      'false',
    ])
    const define = { ngDevMode: true, ngI18nClosureMode: 'closure()', other: 1 }
    expect(await values({ define })).toEqual(['true', 'false', 'closure()', 'false'])
  })

  it('takes them from both places that the config can have them in', async () => {
    const plugins = [angular()]
    const resolve = async (config: InlineConfig) => {
      const { define, oxc } = await resolveConfig(
        { root: project, configFile: false, mode: 'production', plugins, ...config },
        'build',
      )
      return [define, oxc && oxc.define]
    }
    const others = { ngI18nClosureMode: 'false', ngJitMode: 'false' }
    const dev = { ngDevMode: 'true', ...others }
    expect(await resolve({ define: { ngDevMode: true } })).toEqual([
      { ...dev, ngDevMode: 'true' },
      dev,
    ])
    expect(await resolve({ oxc: { define: { ngDevMode: 'true' } } })).toEqual([dev, dev])
    const both = { define: { ngDevMode: 'a' }, oxc: { define: { ngDevMode: 'b' } } }
    expect(await resolve(both)).toEqual([
      { ...others, ngDevMode: 'a' },
      { ...others, ngDevMode: 'b' },
    ])
  })

  it('takes them from the config for prebundled dependencies, too', async () => {
    const resolve = async (config: InlineConfig) => {
      const { optimizeDeps } = await resolveConfig(
        { root: project, configFile: false, plugins: [angular()], ...config },
        'serve',
      )
      return optimizeDeps.rolldownOptions!.transform!.define
    }
    expect(await resolve({})).toEqual({ ngJitMode: 'false', ngI18nClosureMode: 'false' })
    expect(await resolve({ define: { ngJitMode: 'true' } })).toEqual({
      ngJitMode: 'true',
      ngI18nClosureMode: 'false',
    })
  })

  // Vite reads the file after the hook `config`: https://vite.dev/guide/env-and-mode#node-env-and-modes
  it('goes by the NODE_ENV of an .env file, as Vite does', async () => {
    const development = ['ngDevMode', 'ngJitMode', 'ngI18nClosureMode', 'true']
    const production = ['false', 'false', 'false', 'false']
    const mode = 'development'
    expect(await values({ mode })).toEqual(development)
    expect(await values({ mode: 'staging' })).toEqual(production)
    // The one of the shell counts more.
    expect(await values({ mode }, {}, 'production')).toEqual(production)
    expect(await values({ mode, define: { ngJitMode: 'true' } })).toEqual([
      'ngDevMode',
      'true',
      'ngI18nClosureMode',
      'true',
    ])
  })
})
