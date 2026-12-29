/**
 * The tsconfig the compiler reads other files with (`tsconfigPath`: `paths`
 * aliases, `baseUrl`, `customConditions`, the `Iterator` lib): the plugin's
 * `tsconfig`, else Vite's `tsconfig`, else the `tsconfig.json` in Vite's
 * root when it exists, as an absolute path. The same lookup as the
 * `strictInjectionParameters` warning (strict-injection-tsconfig.test.ts).
 * Vite's own `tsconfig` is set only from the plugin option, which also turns on
 * its `resolve.tsconfigPaths`.
 *
 * With only the `tsconfig.json` that `ng new` writes (solution style:
 * `files: []` and `references`), an import through a `paths` alias of a
 * `const enum`, a decorator value or a base class is now followed, as by
 * ngtsc compiling with `tsconfig.app.json`.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, relative, resolve } from 'node:path'

import {
  build,
  createServer,
  normalizePath,
  resolveConfig,
  type InlineConfig,
  type Plugin,
  type Rolldown,
} from 'vite'
import { afterAll, beforeEach, describe, expect, it, vi } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'

// Spy on the binding calls, keeping their real behavior.
const spies = vi.hoisted(() => ({
  transformAngularFile: undefined as unknown as ReturnType<typeof vi.fn>,
  extractComponentUrls: undefined as unknown as ReturnType<typeof vi.fn>,
}))

vi.mock('#binding', async (importOriginal) => {
  const actual = await importOriginal<typeof import('#binding')>()
  spies.transformAngularFile = vi.fn(actual.transformAngularFile)
  spies.extractComponentUrls = vi.fn(actual.extractComponentUrls)
  return {
    ...actual,
    transformAngularFile: spies.transformAngularFile,
    extractComponentUrls: spies.extractComponentUrls,
  }
})

beforeEach(() => {
  spies.transformAngularFile.mockClear()
  spies.extractComponentUrls.mockClear()
})

const roots: string[] = []
afterAll(() =>
  roots.forEach((root) => rmSync(root, { recursive: true, force: true, maxRetries: 5 })),
)

function tempRoot(files: Record<string, string | object>): string {
  // By its real path, as Vite hands over module ids (macOS /var -> /private/var).
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-compiler-tsconfig-')))
  roots.push(root)
  for (const [path, contents] of Object.entries(files)) {
    mkdirSync(dirname(join(root, path)), { recursive: true })
    writeFileSync(
      join(root, path),
      typeof contents === 'string' ? contents : JSON.stringify(contents),
    )
  }
  return root
}

/** The plugin once Vite resolved its config in `root`. */
async function resolvedPlugin(
  root: string,
  options: PluginOptions,
  config: InlineConfig = {},
): Promise<{ plugin: Plugin; viteTsconfig: unknown }> {
  const resolved = await resolveConfig(
    {
      root,
      configFile: false,
      logLevel: 'silent',
      plugins: [angular({ workspaceRoot: root, ...options })],
      ...config,
    },
    'build',
  )
  const plugin = resolved.plugins.find((p) => p.name === '@oxc-angular/vite')
  if (!plugin) throw new Error('Failed to find @oxc-angular/vite plugin')
  return { plugin, viteTsconfig: (resolved as { tsconfig?: unknown }).tsconfig }
}

async function transform(plugin: Plugin, file: string, code: string) {
  const handler = plugin.transform
  if (!handler || typeof handler === 'function') throw new Error('Expected a transform handler')
  const errors: string[] = []
  const warnings: string[] = []
  const result = (await handler.handler.call(
    {
      error: ({ message }: { message: string }) => errors.push(message),
      warn: ({ message }: { message: string }) => warnings.push(message),
      addWatchFile: () => {},
    } as any,
    code,
    normalizePath(file),
    {} as any,
  )) as { code: string } | undefined
  return { code: result?.code ?? '', errors, warnings }
}

/** The `tsconfigPath` of each binding call. */
function tsconfigPaths(): unknown[] {
  return [...spies.transformAngularFile.mock.calls, ...spies.extractComponentUrls.mock.calls].map(
    (call) => call[2]?.tsconfigPath,
  )
}

const COMPONENT = `import { Component } from '@angular/core'
@Component({ selector: 'app-x', templateUrl: './x.html' })
export class X {}
`

/** Transform a component (with an external template) and return the `tsconfigPath`s used. */
async function compiledWith(
  root: string,
  options: PluginOptions,
  config?: InlineConfig,
): Promise<unknown[]> {
  writeFileSync(join(root, 'x.html'), '<p>x</p>')
  const { plugin } = await resolvedPlugin(root, options, config)
  const { errors } = await transform(plugin, join(root, 'x.ts'), COMPONENT)
  expect(errors).toEqual([])
  const paths = tsconfigPaths()
  // `transform` and the URL read before it.
  expect(paths).toHaveLength(2)
  return paths
}

const ALL = {
  'tsconfig.json': { compilerOptions: {} },
  'tsconfig.vite.json': { compilerOptions: {} },
  'tsconfig.app.json': { compilerOptions: {} },
}

describe('the tsconfig the compiler reads', () => {
  it("is the plugin's tsconfig when set", async () => {
    const root = tempRoot(ALL)
    const expected = join(root, 'tsconfig.app.json')
    expect(
      await compiledWith(root, { tsconfig: expected }, { tsconfig: 'tsconfig.vite.json' }),
    ).toEqual([expected, expected])
    // Relative to the working directory, made absolute.
    spies.transformAngularFile.mockClear()
    spies.extractComponentUrls.mockClear()
    expect(await compiledWith(root, { tsconfig: relative(process.cwd(), expected) })).toEqual([
      expected,
      expected,
    ])
  })

  it("is Vite's tsconfig without the plugin's, from Vite's root", async () => {
    const root = tempRoot(ALL)
    const expected = join(root, 'tsconfig.vite.json')
    expect(await compiledWith(root, {}, { tsconfig: 'tsconfig.vite.json' })).toEqual([
      expected,
      expected,
    ])
  })

  it("is the root tsconfig.json without the plugin's or Vite's", async () => {
    const root = tempRoot(ALL)
    const expected = join(root, 'tsconfig.json')
    expect(await compiledWith(root, {})).toEqual([expected, expected])
  })

  it('is none when there is no root tsconfig.json', async () => {
    const root = tempRoot({ 'tsconfig.app.json': { compilerOptions: {} } })
    expect(await compiledWith(root, {})).toEqual([undefined, undefined])
  })

  // A root tsconfig.json created after the first transform (while the dev
  // server runs) is used from the next transform: no tsconfig found is not
  // kept for the build.
  it('is the root tsconfig.json once it is created', async () => {
    const root = tempRoot({ 'x.html': '<p>x</p>' })
    const { plugin } = await resolvedPlugin(root, {})
    expect((await transform(plugin, join(root, 'x.ts'), COMPONENT)).errors).toEqual([])
    expect(tsconfigPaths()).toEqual([undefined, undefined])

    spies.transformAngularFile.mockClear()
    spies.extractComponentUrls.mockClear()
    const expected = join(root, 'tsconfig.json')
    writeFileSync(expected, JSON.stringify({ compilerOptions: {} }))
    expect((await transform(plugin, join(root, 'x.ts'), COMPONENT)).errors).toEqual([])
    expect(tsconfigPaths()).toEqual([expected, expected])
  })

  it("does not set Vite's tsconfig without the plugin option", async () => {
    const root = tempRoot(ALL)
    expect((await resolvedPlugin(root, {})).viteTsconfig).toBeUndefined()
    const app = join(root, 'tsconfig.app.json')
    // Vite keeps it with `/` separators, also on Windows.
    const viteTsconfig = (await resolvedPlugin(root, { tsconfig: app })).viteTsconfig
    expect(resolve(String(viteTsconfig))).toBe(app)
  })
})

describe("Vite's `resolve.tsconfigPaths`", () => {
  const config = (root: string, options: PluginOptions, resolve?: InlineConfig['resolve']) => ({
    root,
    configFile: false as const,
    logLevel: 'silent' as const,
    plugins: [angular({ workspaceRoot: root, zoneless: true, ...options })],
    resolve,
  })

  /** Where the client and the server of a dev server find `id` from `src/app.ts`. */
  async function resolved(
    root: string,
    id: string,
    options: PluginOptions,
    resolve?: InlineConfig['resolve'],
  ) {
    const server = await createServer({
      ...config(root, options, resolve),
      optimizeDeps: { noDiscovery: true, include: [] },
      server: { middlewareMode: true, ws: false, watch: null },
    })
    try {
      const { client, ssr } = server.environments
      const files = [client, ssr].map(async ({ pluginContainer }) => {
        const found = await pluginContainer.resolveId(id, join(root, 'src/app.ts'))
        const file = found?.id.replace(/\?.*$/, '')
        return file ? relative(root, file).replaceAll('\\', '/') : undefined
      })
      return await Promise.all(files)
    } finally {
      await server.close()
    }
  }

  /** What a build makes of `src/app.ts`. */
  async function built(root: string, options: PluginOptions): Promise<string> {
    const { output } = (await build({
      ...config(root, options),
      build: { write: false, rolldownOptions: { input: join(root, 'src/app.ts') } },
    })) as Rolldown.RolldownOutput
    return output[0].code
  }

  it('is on with the plugin option, unless the config says something else', async () => {
    const root = tempRoot({
      'tsconfig.json': { files: [], references: [{ path: './tsconfig.app.json' }] },
      'tsconfig.app.json': {
        compilerOptions: { paths: { '@lib/*': ['./src/lib/*'] } },
        include: ['src'],
      },
      'src/app.ts': "import '@lib/util'",
      'src/lib/util.ts': 'export const x = 1',
    })
    const options = { tsconfig: join(root, 'tsconfig.app.json') }
    const id = '@lib/util'
    const found = ['src/lib/util.ts', 'src/lib/util.ts']
    const nothing = [undefined, undefined]
    expect(await resolved(root, id, options)).toEqual(found)
    expect(await resolved(root, id, options, { tsconfigPaths: false })).toEqual(nothing)
    expect(await resolved(root, id, {})).toEqual(nothing)
    expect(await resolved(root, id, {}, { tsconfigPaths: true })).toEqual(found)
  })

  /** An app that imports the installed package `kit`, with `paths` for it. */
  const withKit = (path: string) =>
    tempRoot({
      'tsconfig.json': { compilerOptions: { paths: { kit: [path] } } },
      'tsconfig.app.json': { extends: './tsconfig.json', include: ['src'] },
      'src/app.ts': "import { kit } from 'kit'\nconsole.log(kit)",
      'kit/index.ts': "export const kit: string = 'from the sources'",
      'types/kit.d.ts': 'export declare const kit: string',
      'node_modules/kit/package.json': { name: 'kit', type: 'module', main: 'index.js' },
      'node_modules/kit/index.js': "export const kit = 'installed'",
    })

  // As in `ng build`.
  it('puts `paths` before an installed package, in dev and in builds', async () => {
    const root = withKit('./kit/index.ts')
    const options = { tsconfig: join(root, 'tsconfig.app.json') }
    expect(await resolved(root, 'kit', options)).toEqual(['kit/index.ts', 'kit/index.ts'])
    expect(await built(root, options)).toContain('from the sources')
  })

  // `ng build` passes over it: it only has types for the package.
  it('is off if an entry of `paths` names a declaration file', async () => {
    const root = withKit('./types/kit.d.ts')
    const options = { tsconfig: join(root, 'tsconfig.app.json') }
    const file = 'node_modules/kit/index.js'
    expect(await resolved(root, 'kit', options)).toEqual([file, file])
    expect(await built(root, options)).toContain('installed')
  })

  it('finds an installed package if `paths` names its types without the extension', async () => {
    const root = withKit('./types/kit')
    const file = 'node_modules/kit/index.js'
    const options = { tsconfig: join(root, 'tsconfig.app.json') }
    expect(await resolved(root, 'kit', options)).toEqual([file, file])
    expect(await built(root, options)).toContain('installed')
  })

  /** Whether the plugin turns it on for a `tsconfig.json` that extends one with `compilerOptions`. */
  async function isOn(viteVersion: string, command: 'build' | 'serve', compilerOptions: object) {
    const root = tempRoot({
      'tsconfig.json': { extends: './tsconfig.base.json' },
      'tsconfig.base.json': { compilerOptions },
    })
    const plugin = angular({ tsconfig: join(root, 'tsconfig.json') }).find(
      ({ name }) => name === '@oxc-angular/vite',
    )
    const { resolve } = await (plugin!.config as Function).call(
      { meta: { viteVersion } },
      {},
      { command, mode: 'production' },
    )
    return resolve?.tsconfigPaths === true
  }

  // Vite looks for each import with it.
  it('is off if the tsconfig has nothing for it', async () => {
    for (const command of ['build', 'serve'] as const) {
      expect(await isOn('8.3.0', command, { strict: true })).toBe(false)
      expect(await isOn('8.3.0', command, { baseUrl: '.' })).toBe(true)
      expect(await isOn('8.3.0', command, { rootDirs: ['src', 'gen'] })).toBe(true)
    }
  })

  // They read the nearest `tsconfig.json`, and not the one of the option.
  it('is off in builds of Vite 8.2 and older', async () => {
    const paths = { '@lib/*': ['./lib/*'] }
    expect(await isOn('8.2.6', 'build', { paths })).toBe(false)
    expect(await isOn('8.2.6', 'serve', { paths })).toBe(true)
    expect(await isOn('8.3.0', 'build', { paths })).toBe(true)
    expect(await isOn('9.0.0', 'build', { paths })).toBe(true)
  })
})

// The workspace `tsconfig.json` and app `tsconfig.app.json` of `ng new`,
// with a `paths` alias in one of them.
function ngNewProject(pathsIn: 'tsconfig.json' | 'tsconfig.app.json'): Record<string, string> {
  const paths = { '@app/*': ['./src/app/*'] }
  return {
    'tsconfig.json': `{
  // Comments and trailing commas, as ng new writes them.
  "compileOnSave": false,
  "compilerOptions": {
    "strict": true,
    "experimentalDecorators": true,
    "target": "ES2022",
    "module": "preserve",
    ${pathsIn === 'tsconfig.json' ? `"paths": ${JSON.stringify(paths)},` : ''}
  },
  "angularCompilerOptions": { "strictInjectionParameters": true },
  "files": [],
  "references": [{ "path": "./tsconfig.app.json" }, { "path": "./tsconfig.spec.json" }]
}
`,
    'tsconfig.app.json': JSON.stringify({
      extends: './tsconfig.json',
      compilerOptions: {
        outDir: './out-tsc/app',
        types: [],
        ...(pathsIn === 'tsconfig.app.json' && { paths }),
      },
      include: ['src/**/*.ts'],
      exclude: ['src/**/*.spec.ts'],
    }),
    'tsconfig.spec.json': JSON.stringify({
      extends: './tsconfig.json',
      compilerOptions: { outDir: './out-tsc/spec', types: ['vitest/globals'] },
      include: ['src/**/*.ts'],
    }),
    'src/app/shared/values.ts': `export const SELECTOR = 'app-root'
export const enum Color { Red = 1, Green = 2 }
`,
    'src/app/shared/base.ts': `import { Directive } from '@angular/core'
@Directive()
export abstract class Base { constructor(x: string) {} }
`,
  }
}

const APP = `import { Component } from '@angular/core'
import { Color, SELECTOR } from '@app/shared/values'
import { Base } from '@app/shared/base'

@Component({ selector: SELECTOR, template: '' })
export class App extends Base {
  color = Color.Green
}
`

describe('with only the root tsconfig.json', () => {
  it.each(['tsconfig.json', 'tsconfig.app.json'] as const)(
    'follows a paths alias (set in %s) to a const enum, a decorator value and a base class',
    async (pathsIn) => {
      const root = tempRoot(ngNewProject(pathsIn))
      const compile = async (strictInjectionParameters: boolean) => {
        const { plugin } = await resolvedPlugin(root, { strictInjectionParameters })
        return transform(plugin, join(root, 'src/app/app.ts'), APP)
      }

      const { code } = await compile(false)
      expect(code).toContain('selectors:[["app-root"]]')
      expect(code).toContain('color = 2 /* Color.Green */')
      // NG2016, as ngtsc reports it for the base read through the alias.
      const { errors } = await compile(true)
      expect(errors).toHaveLength(1)
      expect(errors[0]).toContain('The component App inherits its constructor from Base')
    },
  )

  // ngtsc compiles src/app with tsconfig.app.json: its `lib` gives the global
  // `Iterator` a value, so the parameter has a token (no NG2003), although
  // the root tsconfig.json (target ES2022, no lib) gives it none.
  it('reads lib from the referenced project that includes the file', async () => {
    const files = ngNewProject('tsconfig.json')
    const app = JSON.parse(files['tsconfig.app.json'])
    app.compilerOptions.lib = ['es2025', 'dom']
    files['tsconfig.app.json'] = JSON.stringify(app)
    const root = tempRoot(files)
    const { plugin } = await resolvedPlugin(root, { strictInjectionParameters: true })
    const source = `import { Injectable } from '@angular/core'
@Injectable({ providedIn: 'root' })
export class Svc { constructor(it: Iterator<number>) {} }
`
    const { code, errors } = await transform(plugin, join(root, 'src/app/svc.ts'), source)

    // As ngtsc emits it with tsconfig.app.json.
    expect(errors).toEqual([])
    expect(code).toContain('i0.ɵɵinject(Iterator)')
  })

  it('reads nothing through the alias without it', async () => {
    const files = ngNewProject('tsconfig.json')
    delete (files as Record<string, string | undefined>)['tsconfig.json']
    const root = tempRoot(files)
    const { plugin } = await resolvedPlugin(root, { strictInjectionParameters: true })
    const { code, errors, warnings } = await transform(plugin, join(root, 'src/app/app.ts'), APP)

    // ngtsc has a value with the `paths`, which nothing here tells.
    expect(errors).toEqual([])
    expect(warnings.join('\n')).toMatch(
      /@Component\.selector depends on '\w+', whose value could not be read from the module/,
    )
    expect(code).not.toContain('app-root')
  })
})
