/**
 * The packages and defines of server environments (SSR), in dev and in builds.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import {
  build,
  createLogger,
  createServer,
  resolveConfig,
  type InlineConfig,
  type ResolvedConfig,
  type Rolldown,
} from 'vite'
import { afterEach, describe, expect, it } from 'vitest'

import { angularPackages } from '../vite-plugin/angular-server-plugin.js'
import { angular, type PluginOptions } from '../vite-plugin/index.js'

const cleanups: (() => unknown)[] = []

afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup()
})

/** Writes `files` into a new directory. A JSON one is given as its value. */
function write(files: Record<string, string | object>): string {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'server-environment-')))
  cleanups.push(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
  for (const [file, content] of Object.entries(files)) {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), typeof content === 'string' ? content : JSON.stringify(content))
  }
  return root
}

const forAngular = { peerDependencies: { '@angular/core': '*' } }

/** A package that tells whether it runs on a server. */
const mode = { type: 'module', exports: './index.js' }
const modeOf = (name: string) =>
  `export const ${name} = typeof ngServerMode === 'undefined' ? '${name} none' : '${name} ' + ngServerMode`

const app = {
  'package.json': { dependencies: { lib: '*', other: '*' } },
  'main.ts': `import { lib } from 'lib';
import { other } from 'other';
export const modes = [lib, other, String(typeof ngServerMode !== 'undefined' && ngServerMode)];
declare const ngServerMode: boolean;
`,
  'node_modules/lib/package.json': { ...mode, ...forAngular },
  'node_modules/lib/index.js': modeOf('lib'),
  'node_modules/other/package.json': mode,
  'node_modules/other/index.js': modeOf('other'),
}

function config(root: string, options: PluginOptions = {}, inline: InlineConfig = {}) {
  return {
    root,
    configFile: false,
    logLevel: 'silent',
    ...inline,
    plugins: [inline.plugins, angular({ workspaceRoot: root, zoneless: true, ...options })],
  } satisfies InlineConfig
}

describe('a server environment', () => {
  it('runs Angular packages with `ngServerMode` in dev', async () => {
    const server = await createServer({
      ...config(write(app)),
      server: { middlewareMode: true, ws: false, watch: null },
      optimizeDeps: { noDiscovery: true, include: [] },
    })
    cleanups.push(() => server.close())
    // Node.js loads the other package.
    expect((await server.ssrLoadModule('/main.ts')).modes).toEqual([
      'lib true',
      'other none',
      'true',
    ])
    const { code } = (await server.environments.client.transformRequest('/main.ts'))!
    expect(code).toMatch(/typeof ngServerMode !== .undefined. && ngServerMode/)
  })

  it('has Angular packages in the bundle', async () => {
    const root = write(app)
    const { output } = (await build({
      ...config(root),
      build: { ssr: join(root, 'main.ts'), write: false, minify: false },
    })) as Rolldown.RolldownOutput
    expect(output[0].code).toContain('lib ')
    expect(output[0].imports).toEqual(['other'])
  })

  const names = ['lib']
  it.each<[InlineConfig, PluginOptions, unknown, string | undefined]>([
    [{}, {}, names, 'true'],
    [{ ssr: { noExternal: ['own'] } }, {}, ['own', ...names], 'true'],
    [{ ssr: { noExternal: true } }, {}, true, 'true'],
    [{ ssr: { external: true } }, {}, [], 'true'],
    // Of a library, which leaves them to the app.
    [{}, { compilationMode: 'partial' }, [], 'true'],
    // Vitest runs the tests of client code there, too.
    [{ plugins: [[{ name: 'vitest' }]] }, {}, [], undefined],
  ])('has the packages of the user as well: %j %j', async (inline, options, expected, define) => {
    const root = write(app)
    for (const command of ['serve', 'build'] as const) {
      const { environments }: ResolvedConfig = await resolveConfig(
        config(root, options, { build: { ssr: 'main.ts' }, ...inline }),
        command,
      )
      expect(environments.ssr!.resolve.noExternal).toEqual(expected)
      // As with ng-packagr, a library's build leaves the mode to the app, too.
      const isLibrary = command === 'build' && options.compilationMode === 'partial'
      expect(environments.ssr!.define?.ngServerMode).toBe(isLibrary ? undefined : define)
      expect(environments.client!.resolve.noExternal).toEqual([])
      expect(environments.client!.define?.ngServerMode).not.toBe('true')
    }
  })

  it('warns when Node.js would load a package that needs the linker', async () => {
    const warningsOf = async (inline: InlineConfig, options?: PluginOptions) => {
      const warnings: string[] = []
      const customLogger = createLogger('silent')
      customLogger.warn = (message) => void warnings.push(message)
      const root = write(app)
      await resolveConfig(
        config(root, options, { build: { ssr: 'main.ts' }, customLogger, ...inline }),
        'build',
      )
      return warnings.filter((message) => message.includes('`external`'))
    }
    expect(await warningsOf({ ssr: { external: ['other', 'lib', 'lib/sub'] } })).toEqual([
      expect.stringMatching(/environment `ssr` contain lib, lib\/sub\. .* the JIT compiler/),
    ])
    expect(
      await warningsOf({ environments: { ssr: { resolve: { external: ['lib'] } } } }),
    ).toHaveLength(1)
    expect(await warningsOf({ ssr: { external: ['other', 'library'] } })).toEqual([])
    // `vite build --app` resolves the config again for each environment.
    const warnings: string[] = []
    const customLogger = createLogger('silent')
    customLogger.warn = (message) => void warnings.push(message)
    const inline = config(write(app), {}, { customLogger, ssr: { external: ['lib'] } })
    for (let round = 0; round < 3; round++) await resolveConfig(inline, 'build')
    expect(warnings.filter((message) => message.includes('`external`'))).toHaveLength(1)
    // Not of the client, and not of a library, which leaves them to the app.
    expect(
      await warningsOf({ environments: { client: { resolve: { external: ['lib'] } } } }),
    ).toEqual([])
    expect(
      await warningsOf({ ssr: { external: ['lib'] } }, { compilationMode: 'partial' }),
    ).toEqual([])
  })
})

describe('angularPackages', () => {
  it('finds what depends on `@angular/core`', () => {
    const root = write({
      'package.json': { dependencies: { root: '*', missing: '*' } },
      'node_modules/root/package.json': forAngular,
      'node_modules/@angular/core/package.json': { peerDependencies: { rxjs: '*' } },
      'node_modules/rxjs/package.json': {},
      'apps/web/package.json': {
        dependencies: { '@angular/core': '*', a: '*', b: '*', broken: '*', rxjs: '*' },
        devDependencies: { dev: '*' },
      },
      'apps/web/node_modules/b/package.json': { dependencies: { '@angular/core': '*' } },
      'apps/web/node_modules/dev/package.json': {
        ...forAngular,
        devDependencies: { 'not-installed-for-it': '*' },
      },
      'node_modules/not-installed-for-it/package.json': forAngular,
      'apps/web/node_modules/broken/package.json': '{',
      // A package of pnpm, with its dependency.
      'store/a/node_modules/a/package.json': { ...forAngular, dependencies: { c: '*' } },
      'store/a/node_modules/c/package.json': forAngular,
    })
    symlinkSync(join(root, 'store/a/node_modules/a'), join(root, 'apps/web/node_modules/a'), 'dir')
    expect(angularPackages(join(root, 'apps/web')).sort()).toEqual(
      ['@angular/core', 'a', 'b', 'c', 'dev', 'root'].sort(),
    )
  })

  // As its source: Vite never makes the linked package itself external.
  it('finds what a linked package of the workspace depends on', () => {
    const root = write({
      'apps/web/package.json': { dependencies: { ui: '*', plain: '*' } },
      'packages/ui/package.json': {
        dependencies: { material: '*' },
        devDependencies: { '@angular/core': '*' },
      },
      'packages/ui/node_modules/material/package.json': {
        ...forAngular,
        dependencies: { cdk: '*' },
      },
      'packages/ui/node_modules/cdk/package.json': forAngular,
      'packages/ui/node_modules/@angular/core/package.json': {},
      'packages/plain/package.json': { dependencies: { forms: '*', other: '*' } },
      'packages/plain/node_modules/forms/package.json': forAngular,
      'packages/plain/node_modules/other/package.json': { dependencies: { hidden: '*' } },
      'packages/plain/node_modules/hidden/package.json': forAngular,
    })
    mkdirSync(join(root, 'apps/web/node_modules'))
    for (const name of ['ui', 'plain']) {
      symlinkSync(join(root, 'packages', name), join(root, 'apps/web/node_modules', name), 'dir')
    }
    expect(angularPackages(join(root, 'apps/web')).sort()).toEqual(
      ['@angular/core', 'cdk', 'forms', 'material'].sort(),
    )
  })
})
