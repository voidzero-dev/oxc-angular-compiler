import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { build, createLogger, createServer, normalizePath, type Plugin, type Rolldown } from 'vite'
import { afterAll, describe, expect, it } from 'vitest'

import { fileReplacementsPlugin } from '../vite-plugin/angular-file-replacements-plugin.js'
import { angular, type PluginOptions } from '../vite-plugin/index.js'

const roots: string[] = []
// Newest first: a symlink goes before its target, which `rmSync` cannot remove once dangling.
afterAll(() => roots.reverse().forEach((root) => rmSync(root, { recursive: true, force: true })))

/**
 * An app whose `main.ts` reads `environment.ts` (no decorator, like the CLI's
 * environment files) and `app.component.ts` (a component), each with a
 * replacement under `src/replacements` that imports a sibling of its own.
 */
function tempRoot(): string {
  // Real path: Vite resolves ids to real paths, and the tests compare them.
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-file-replacements-')))
  roots.push(root)
  const write = (file: string, code: string) => {
    mkdirSync(join(root, file, '..'), { recursive: true })
    writeFileSync(join(root, file), code)
  }
  write(
    'src/main.ts',
    "import { environment } from './environment'\n" +
      "import environmentSource from './environment.ts?raw'\n" +
      "import { AppComponent } from './app.component'\n" +
      'console.log(environment, environmentSource, AppComponent)\n',
  )
  write('src/environment.ts', "export const environment = 'DEV_ENVIRONMENT'\n")
  write(
    'src/app.component.ts',
    "import { Component } from '@angular/core'\n" +
      "@Component({ selector: 'app-root', template: 'DEV_TEMPLATE' })\n" +
      'export class AppComponent {}\n',
  )
  write(
    'src/replacements/environment.prod.ts',
    "import { suffix } from './suffix'\nexport const environment = 'PROD_ENVIRONMENT' + suffix\n",
  )
  write('src/replacements/suffix.ts', "export const suffix = '_SUFFIX'\n")
  write(
    'src/replacements/app.component.prod.ts',
    "import { Component } from '@angular/core'\n" +
      "@Component({ selector: 'app-root', templateUrl: './app.component.prod.html' })\n" +
      'export class AppComponent {}\n',
  )
  write('src/replacements/app.component.prod.html', 'PROD_TEMPLATE')
  return root
}

const fileReplacements = [
  { replace: 'src/environment.ts', with: 'src/replacements/environment.prod.ts' },
  { replace: 'src/app.component.ts', with: 'src/replacements/app.component.prod.ts' },
]

async function buildApp(
  root: string,
  options: PluginOptions,
  plugins: Plugin[] = [],
  preserveSymlinks = false,
  warnings: string[] = [],
): Promise<string> {
  const output = (await build({
    root,
    configFile: false,
    logLevel: 'warn',
    customLogger: {
      ...createLogger('silent'),
      warn: (message) => void warnings.push(message),
      warnOnce: (message) => void warnings.push(message),
    },
    resolve: { preserveSymlinks },
    plugins: [...plugins, angular({ workspaceRoot: root, liveReload: false, ...options })],
    build: {
      write: false,
      minify: false,
      rolldownOptions: { input: join(root, 'src/main.ts'), external: [/^@angular\//] },
    },
  })) as Rolldown.RolldownOutput
  return output.output.map((chunk) => (chunk.type === 'chunk' ? chunk.code : '')).join()
}

describe('fileReplacements', () => {
  it('replaces every module in a build, also files without an Angular decorator', async () => {
    const code = await buildApp(tempRoot(), { fileReplacements })

    expect(code).toContain('PROD_ENVIRONMENT')
    expect(code).toContain('_SUFFIX')
    // `?raw` keeps its query and reads the replacement too.
    expect(code).toContain("export const environment = 'PROD_ENVIRONMENT' + suffix")
    expect(code).not.toContain('DEV_ENVIRONMENT')
    // The replacement's own template, read relative to the replacement.
    expect(code).toContain('PROD_TEMPLATE')
    expect(code).not.toContain('DEV_TEMPLATE')
  })

  it('replaces only the listed modules', async () => {
    const code = await buildApp(tempRoot(), { fileReplacements: [fileReplacements[0]] })

    expect(code).toContain('PROD_ENVIRONMENT')
    expect(code).toContain('DEV_TEMPLATE')
    expect(code).not.toContain('PROD_TEMPLATE')
  })

  it('leaves every module alone without fileReplacements', async () => {
    const code = await buildApp(tempRoot(), {})

    expect(code).toContain('DEV_ENVIRONMENT')
    expect(code).toContain('DEV_TEMPLATE')
  })

  it.each([false, true])(
    'replaces when workspaceRoot is reached through a symlink (preserveSymlinks: %s)',
    async (preserveSymlinks) => {
      const root = tempRoot()
      // Also imported directly: it must stay one module, under one id.
      writeFileSync(
        join(root, 'src/main.ts'),
        "import { environment } from './environment'\n" +
          "import { environment as direct } from './replacements/environment.prod'\n" +
          "import { AppComponent } from './app.component'\n" +
          'console.log(environment, direct, AppComponent)\n',
      )
      const link = `${root}-link`
      // 'junction' lets Windows link a directory without admin rights; ignored elsewhere.
      symlinkSync(root, link, 'junction')
      roots.push(link)

      const code = await buildApp(
        link,
        { workspaceRoot: link, fileReplacements },
        [],
        preserveSymlinks,
      )

      expect(code.match(/PROD_ENVIRONMENT/g)).toHaveLength(1)
      expect(code).not.toContain('DEV_ENVIRONMENT')
      expect(code).toContain('PROD_TEMPLATE')
    },
  )

  it.each([false, true])(
    'replaces a module that an earlier pre plugin resolves itself (symlinked root: %s)',
    async (symlinked) => {
      let root = tempRoot()
      if (symlinked) {
        const link = `${root}-link`
        symlinkSync(root, link, 'junction')
        roots.push(link)
        root = link
      }
      // Like a tsconfig-paths plugin listed before `angular()`: it returns the
      // id, spelled through the root it was given, without asking the other
      // resolvers.
      const earlyResolver: Plugin = {
        name: 'early-resolver',
        enforce: 'pre',
        resolveId(source) {
          if (source === './environment') return normalizePath(join(root, 'src/environment.ts'))
        },
      }

      const code = await buildApp(root, { workspaceRoot: root, fileReplacements }, [earlyResolver])

      expect(code).toContain('PROD_ENVIRONMENT')
      expect(code).not.toContain('DEV_ENVIRONMENT')
    },
  )

  it.each(['rolldown-plugin-dts:generate', 'vite:dts', 'unplugin-dts'])(
    'keeps the original files in a build that emits declarations (%s), with one warning',
    async (name) => {
      const warnings: string[] = []
      const code = await buildApp(
        tempRoot(),
        { fileReplacements },
        [{ name, apply: 'build' }],
        false,
        warnings,
      )

      // The `.d.ts` files describe the original files, so the JS does too.
      expect(code).toContain('DEV_ENVIRONMENT')
      expect(code).toContain('DEV_TEMPLATE')
      expect(code).not.toContain('PROD_ENVIRONMENT')
      expect(code).not.toContain('PROD_TEMPLATE')
      // Two replaced files, one warning.
      expect(warnings.filter((w) => w.includes('fileReplacements is not applied'))).toHaveLength(1)
    },
  )

  it.each([
    [{}, false],
    [false, true],
  ])('follows tsdown’s resolved dts option (dts: %j replaces: %s)', async (dts, replaces) => {
    const root = tempRoot()
    const plugin = angular({ workspaceRoot: root, fileReplacements }).find(
      (p) => p.name === '@oxc-angular/vite-file-replacements',
    ) as Plugin & { tsdownConfigResolved: (config: { dts?: unknown }) => void }
    // As tsdown runs a format's build: its cjs JS build lists no declarations
    // plugin, only tsdown's own plugins.
    plugin.tsdownConfigResolved({ dts })
    await (plugin.options as (options: object) => Promise<void>)({
      plugins: [[{ name: 'tsdown:shebang' }]],
    })
    const hook = plugin.resolveId as {
      handler: (this: unknown, source: string, importer?: string, options?: object) => unknown
    }
    const warnings: string[] = []
    const context = {
      resolve: async () => ({ id: normalizePath(join(root, 'src/environment.ts')) }),
      warn: (message: string) => void warnings.push(message),
    }

    const resolved = await hook.handler.call(context, './environment', undefined, {})

    const file = replaces ? 'src/replacements/environment.prod.ts' : 'src/environment.ts'
    expect(resolved).toEqual({ id: normalizePath(join(root, file)) })
    expect(warnings).toHaveLength(replaces ? 0 : 1)
  })

  it.each([
    ['tsdown < 0.21.9 formats', [{ name: 'tsdown:shebang' }]],
    ['concurrent Rolldown builds', []],
  ])('keeps skipping when a later build lists no declarations plugin (%s)', async (_, shared) => {
    const root = tempRoot()
    const plugin = angular({ workspaceRoot: root, fileReplacements }).find(
      (p) => p.name === '@oxc-angular/vite-file-replacements',
    ) as Plugin
    const options = plugin.options as (options: object) => Promise<void>
    // Both builds' `options` run at once, before any `resolveId`: one lists the
    // declarations plugin, the other (JS only) does not, and its check ends last.
    await Promise.all([
      options({ plugins: [...shared, { name: 'rolldown-plugin-dts:generate' }] }),
      options({ plugins: new Promise((done) => setTimeout(() => done(shared), 10)) }),
    ])
    const hook = plugin.resolveId as {
      handler: (this: unknown, source: string, importer?: string, options?: object) => unknown
    }
    const context = {
      resolve: async () => ({ id: normalizePath(join(root, 'src/environment.ts')) }),
      warn: () => {},
    }

    await expect(hook.handler.call(context, './environment', undefined, {})).resolves.toEqual({
      id: normalizePath(join(root, 'src/environment.ts')),
    })
  })

  it('serves the replacement in dev, for the client and SSR', async () => {
    const root = tempRoot()
    const server = await createServer({
      root,
      configFile: false,
      logLevel: 'silent',
      server: { middlewareMode: true, ws: false },
      optimizeDeps: { noDiscovery: true },
      // The dev server emits no declarations, whatever the build would do.
      build: { rolldownOptions: { plugins: [{ name: 'rolldown-plugin-dts:generate' }] } },
      plugins: [
        {
          // Nothing to resolve `@angular/core` from in the temp root.
          name: 'external-angular',
          resolveId: (source) =>
            source.startsWith('@angular/') ? { id: source, external: true } : null,
        },
        angular({ workspaceRoot: root, fileReplacements }),
      ],
    })
    try {
      const main = await server.transformRequest('/src/main.ts')
      expect(main?.code).toContain('"/src/replacements/environment.prod.ts"')
      expect(main?.code).toContain('"/src/replacements/app.component.prod.ts"')

      const ssr = await server.environments.ssr.pluginContainer.resolveId(
        './environment',
        join(root, 'src/main.ts'),
      )
      expect(ssr?.id).toBe(normalizePath(join(root, 'src/replacements/environment.prod.ts')))

      // HMR is keyed by the replacement, the file the component lives in.
      const component = await server.transformRequest('/src/replacements/app.component.prod.ts')
      expect(component?.code).toContain('angular:component-update')
      expect(component?.code).toContain(
        encodeURIComponent(
          `${normalizePath(join(root, 'src/replacements/app.component.prod.ts'))}@AppComponent`,
        ),
      )
    } finally {
      await server.close()
    }
  })

  it.each([true, false])(
    'replaces without a Vite environment, as in a plain Rolldown / tsdown build (resolve.symlinks: %s)',
    async (symlinks) => {
      const real = tempRoot()
      const link = `${real}-link`
      symlinkSync(real, link, 'junction')
      roots.push(link)
      // Rolldown ids are real paths unless `resolve.symlinks: false`.
      const ids = normalizePath(symlinks ? real : link)
      const plugin = fileReplacementsPlugin({
        [join(link, 'src/environment.ts')]: join(link, 'src/replacements/environment.prod.ts'),
      })
      ;(plugin.options as (options: object) => void)({ resolve: { symlinks } })
      const hook = plugin.resolveId as {
        handler: (this: unknown, source: string, importer?: string, options?: object) => unknown
      }
      // Only what Rolldown's plugin context offers: `resolve`, no `environment`.
      const context = { resolve: async () => ({ id: `${ids}/src/environment.ts?raw` }) }

      await expect(
        hook.handler.call(context, './environment.ts?raw', undefined, {}),
      ).resolves.toEqual({ id: `${ids}/src/replacements/environment.prod.ts?raw` })
    },
  )
})
