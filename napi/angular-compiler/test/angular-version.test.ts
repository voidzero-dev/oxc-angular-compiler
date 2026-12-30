import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import {
  createBuilder,
  createLogger,
  createServer,
  type InlineConfig,
  normalizePath,
  preview,
} from 'vite'
import { afterEach, describe, expect, it } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'
import {
  installedAngularVersion,
  parseAngularVersion,
} from '../vite-plugin/utils/angular-version.js'

const dirs: string[] = []

/** A project directory with `@angular/core` at `version` installed, if any. */
function project(version?: string): string {
  const dir = mkdtempSync(join(tmpdir(), 'angular-version-'))
  dirs.push(dir)
  if (version) install(dir, version)
  return dir
}

/** `@angular/core` at `version` in `dir/node_modules`. */
function install(dir: string, version: string): void {
  const core = join(dir, 'node_modules/@angular/core')
  mkdirSync(core, { recursive: true })
  writeFileSync(join(core, 'package.json'), JSON.stringify({ name: '@angular/core', version }))
}

afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true, maxRetries: 5 })
})

describe('parseAngularVersion', () => {
  it('reads stable and prerelease versions', () => {
    expect(parseAngularVersion('22.1.3')).toEqual({ major: 22, minor: 1, patch: 3 })
    expect(parseAngularVersion('22.2.0-next.3')).toEqual({
      major: 22,
      minor: 2,
      patch: 0,
      prerelease: 'next.3',
    })
    expect(parseAngularVersion('21.0.0+sha-abc')).toEqual({ major: 21, minor: 0, patch: 0 })
  })

  it("leaves out a build of Angular's own repository and anything else", () => {
    expect(parseAngularVersion('0.0.0-PLACEHOLDER')).toBeUndefined()
    expect(parseAngularVersion('22')).toBeUndefined()
    expect(parseAngularVersion(undefined)).toBeUndefined()
  })
})

describe('installedAngularVersion', () => {
  it('finds @angular/core from a nested directory', () => {
    const root = project('21.2.1')
    const nested = join(root, 'apps/app')
    mkdirSync(nested, { recursive: true })
    expect(installedAngularVersion(nested)).toEqual({ major: 21, minor: 2, patch: 1 })
  })

  it('resolves a relative root first', () => {
    // `.` in an app whose packages are hoisted to the workspace above it.
    const root = project('21.2.1')
    const nested = join(root, 'apps/app')
    mkdirSync(nested, { recursive: true })
    const cwd = process.cwd()
    process.chdir(nested)
    try {
      expect(installedAngularVersion('.')).toEqual({ major: 21, minor: 2, patch: 1 })
    } finally {
      process.chdir(cwd)
    }
  })

  it('reads a package.json with a byte order mark', () => {
    const root = project('21.2.1')
    const file = join(root, 'node_modules/@angular/core/package.json')
    writeFileSync(file, `\uFEFF${readFileSync(file, 'utf8')}`)
    expect(installedAngularVersion(root)).toEqual({ major: 21, minor: 2, patch: 1 })
  })

  it('gives undefined without a readable package', () => {
    const root = project()
    mkdirSync(join(root, 'node_modules/@angular/core'), { recursive: true })
    writeFileSync(join(root, 'node_modules/@angular/core/package.json'), '{')
    expect(installedAngularVersion(root)).toBeUndefined()
  })
})

const SOURCE = `import { Component } from '@angular/core';
import { Cmp } from './cmp';

@Component({
  selector: 'app-root',
  template: '@defer { <cmp-a /> }',
  deferredImports: [Cmp],
})
export class AppComponent {}
`

/** The plugin's output for `SOURCE` in `root`, or the error it reports. */
async function transform(options: PluginOptions, root: string): Promise<string> {
  const plugin = angular(options).find((candidate) => candidate.name === '@oxc-angular/vite')
  if (!plugin?.transform || typeof plugin.transform === 'function') {
    throw new Error('Expected plugin transform handler')
  }
  const configResolved = plugin.configResolved as unknown as
    | { handler: (config: unknown) => void }
    | ((config: unknown) => void)
  const config = { root, build: {}, isProduction: false }
  if (typeof configResolved === 'function') configResolved(config)
  else configResolved?.handler(config)
  try {
    const result = await plugin.transform.handler.call(
      {
        error({ message }: { message: string }) {
          throw new Error(message)
        },
        warn() {},
      } as any,
      SOURCE,
      normalizePath(join(root, 'src/app.component.ts')),
      {} as any,
    )
    return (result as { code: string }).code
  } catch (error) {
    return `ERROR ${(error as Error).message}`
  }
}

describe('angularVersion default', () => {
  it('compiles the array deferredImports of an Angular 22.1 project', async () => {
    const root = project('22.1.0')
    const code = await transform({ workspaceRoot: root }, root)
    expect(code).not.toContain('ERROR')
    expect(code).toContain('import("./cmp")')
  })

  it('reports the array deferredImports of an Angular 22.2 project', async () => {
    const root = project('22.2.0')
    const code = await transform({ workspaceRoot: root }, root)
    expect(code).toContain("'deferredImports' must be an object mapping")
  })

  it('prefers the angularVersion option over the installed version', async () => {
    const root = project('22.2.0')
    const code = await transform(
      { workspaceRoot: root, angularVersion: { major: 22, minor: 1, patch: 0 } },
      root,
    )
    expect(code).not.toContain('ERROR')
  })

  it("reads the version installed for Vite's root, not the workspace root", async () => {
    // An app with its own `@angular/core` in a workspace on a newer one.
    const workspace = project('22.2.0')
    const app = join(workspace, 'apps/old')
    install(app, '22.1.0')
    const code = await transform({ workspaceRoot: workspace }, app)
    expect(code).not.toContain('ERROR')
  })

  it('links dependencies for the same version', async () => {
    const workspace = project('22.2.0')
    const app = join(workspace, 'apps/old')
    install(app, '22.1.0')
    const linker = angular({ workspaceRoot: workspace }).find(
      (candidate) => candidate.name === '@oxc-angular/vite-linker',
    ) as any
    const config = linker.config({ root: app }, { command: 'build', mode: 'production' })
    // `+map-local`: the default `sourceMap` maps scripts, not vendor code.
    expect(config.optimizeDeps.rolldownOptions.plugins[0].name).toBe(
      'angular-linker@22.1.0+map-local',
    )
  })
})

describe('warnings about the version', () => {
  /** The warnings of `run`, with a config of Vite for a project with `version`. */
  async function warnings(
    version: string | undefined,
    run: (config: InlineConfig) => Promise<unknown>,
    options: PluginOptions = {},
  ): Promise<string[]> {
    const messages: string[] = []
    const customLogger = createLogger('silent')
    customLogger.warn = (message) => void messages.push(message)
    const root = project(version)
    writeFileSync(join(root, 'main.js'), 'export const main = 1')
    const input = join(root, 'main.js')
    await run({
      root,
      configFile: false,
      customLogger,
      logLevel: 'silent',
      plugins: [angular({ ...options, workspaceRoot: root })],
      builder: {},
      environments: {
        client: { build: { outDir: 'dist/client', rolldownOptions: { input } } },
        ssr: { build: { outDir: 'dist/server', rolldownOptions: { input } } },
      },
      server: { middlewareMode: true, ws: false, watch: null },
      preview: { port: 0 },
    })
    return messages.filter((message) => /is not supported|angularVersion/.test(message))
  }
  const build = async (config: InlineConfig) => (await createBuilder(config)).buildApp()
  const serve = async (config: InlineConfig) => {
    const server = await createServer(config)
    await server.restart()
    await server.close()
  }
  const show = async (config: InlineConfig) => (await preview(config)).close()
  const OLD = [
    '[@oxc-angular/vite] Angular 18.2.1 is not supported: the plugin is for Angular 19 and later. ' +
      'With an older version, the app may show nothing.',
  ]

  it('tell of one that is not supported, once in each build and server', async () => {
    expect(await warnings('18.2.1', build)).toEqual(OLD)
    expect(await warnings('18.2.1', serve)).toEqual(OLD)
    const angularVersion = { major: 18, minor: 2, patch: 1 }
    expect(await warnings(undefined, serve, { angularVersion })).toEqual(OLD)
  })

  it('do not when it is supported or not known, or nothing is compiled', async () => {
    expect(await warnings('19.0.0', build)).toEqual([])
    expect(await warnings('0.0.0-PLACEHOLDER', serve)).toEqual([])
    expect(await warnings(undefined, serve)).toEqual([])
    expect(await warnings('18.2.1', show)).toEqual([])
  })

  // The linker would say that the app has to be updated.
  it('tell of an option that says another version than the installed one', async () => {
    const angularVersion = { major: 21, minor: 0, patch: 0 }
    const expected = [
      '[@oxc-angular/vite] the option angularVersion is 21.0.0, but Angular 22.3.4 is installed. ' +
        'Remove the option from angular() in the Vite config: the plugin then takes the version ' +
        'that is installed.',
    ]
    expect(await warnings('22.3.4', build, { angularVersion })).toEqual(expected)
    expect(await warnings('22.3.4', serve, { angularVersion })).toEqual(expected)
    expect(await warnings('21.1.0', build, { angularVersion })).toHaveLength(1)
    expect(await warnings('21.0.9', build, { angularVersion })).toEqual([])
    expect(await warnings(undefined, build, { angularVersion })).toEqual([])
    expect(await warnings('22.3.4', show, { angularVersion })).toEqual([])
  })
})
