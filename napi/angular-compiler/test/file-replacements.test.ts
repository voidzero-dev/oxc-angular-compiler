import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join } from 'node:path'

import { build, createLogger, createServer, normalizePath, type Plugin, type Rolldown } from 'vite'
import { afterAll, describe, expect, it, onTestFinished, vi } from 'vitest'

import {
  fileReplacementsPlugin,
  type FileReplacementsPlugin,
} from '../vite-plugin/angular-file-replacements-plugin.js'
import { angular, type PluginOptions } from '../vite-plugin/index.js'
import { foldCase, pathKey, swapCase } from '../vite-plugin/utils/case-sensitive.js'

vi.mock('../vite-plugin/utils/case-sensitive.js', async (importOriginal) => {
  const original = await importOriginal<typeof import('../vite-plugin/utils/case-sensitive.js')>()
  return { ...original, pathKey: vi.fn(original.pathKey) }
})

const ignoresCase = existsSync(swapCase(tmpdir()))

const roots: string[] = []
// Newest first: a symlink goes before its target, which `rmSync` cannot remove once dangling.
afterAll(() =>
  roots.reverse().forEach((root) => rmSync(root, { recursive: true, force: true, maxRetries: 5 })),
)

/**
 * An app whose `main.ts` reads `environment.ts` (no decorator, like the CLI's
 * environment files) and `app.component.ts` (a component), each with a
 * replacement under `src/replacements` that imports a sibling of its own.
 * Two more components read their `template` and `templateUrl` from
 * `environment.ts`, as the compiler evaluates them.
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
      "import { ConfigComponent, ConfigUrlComponent } from './config.component'\n" +
      'console.log(environment, environmentSource, AppComponent, ConfigComponent, ConfigUrlComponent)\n',
  )
  write(
    'src/environment.ts',
    "export const environment = 'DEV_ENVIRONMENT'\n" +
      "export const config = { template: 'DEV_CONFIG_TEMPLATE', templateUrl: './dev-config.html' }\n",
  )
  write(
    'src/config.component.ts',
    "import { Component } from '@angular/core'\n" +
      "import { config } from './environment'\n" +
      "@Component({ selector: 'app-config', template: config.template })\n" +
      'export class ConfigComponent { value = config.template }\n' +
      "@Component({ selector: 'app-config-url', templateUrl: config.templateUrl })\n" +
      'export class ConfigUrlComponent {}\n',
  )
  // Next to the component that names them, where ngtsc reads a `templateUrl`
  // from (not next to the file the URL is written in).
  write('src/dev-config.html', 'DEV_CONFIG_HTML')
  write('src/prod-config.html', 'PROD_CONFIG_HTML')
  write(
    'src/app.component.ts',
    "import { Component } from '@angular/core'\n" +
      "@Component({ selector: 'app-root', template: 'DEV_TEMPLATE' })\n" +
      'export class AppComponent {}\n',
  )
  write(
    'src/replacements/environment.prod.ts',
    "import { suffix } from './suffix'\nexport const environment = 'PROD_ENVIRONMENT' + suffix\n" +
      "export const config = { template: 'PROD_CONFIG_TEMPLATE' + suffix, templateUrl: './prod-config.html' }\n",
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

  it('compiles decorator values read from a replaced file from the replacement', async () => {
    const code = await buildApp(tempRoot(), { fileReplacements })

    // The compiled template, evaluated through the replacement and its own `./suffix`.
    expect(code).toContain('"PROD_CONFIG_TEMPLATE_SUFFIX"')
    // The runtime value, from the bundled replacement.
    expect(code).toContain("template: 'PROD_CONFIG_TEMPLATE' + suffix")
    expect(code).not.toContain('DEV_CONFIG_TEMPLATE')
  })

  it('reads a templateUrl from a replaced file from the replacement', async () => {
    const code = await buildApp(tempRoot(), { fileReplacements })

    expect(code).toContain('PROD_CONFIG_HTML')
    expect(code).not.toContain('DEV_CONFIG_HTML')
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
      // The compiler reads the original files too: template and runtime value agree.
      expect(code).toContain('"DEV_CONFIG_TEMPLATE"')
      expect(code).toContain("template: 'DEV_CONFIG_TEMPLATE'")
      expect(code).toContain('DEV_CONFIG_HTML')
      expect(code).not.toContain('PROD_CONFIG')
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
    ) as FileReplacementsPlugin & { tsdownConfigResolved: (config: { dts?: unknown }) => void }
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
    // The compiler gets the same decision, with real paths in native form.
    expect(plugin.compilerReplacements()).toEqual(
      replaces
        ? {
            [join(root, 'src/environment.ts')]: join(root, 'src/replacements/environment.prod.ts'),
            [join(root, 'src/app.component.ts')]: join(
              root,
              'src/replacements/app.component.prod.ts',
            ),
          }
        : undefined,
    )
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
      // No pre-transform of `main.ts`'s imports: it would transform
      // `config.component.ts` in the background, before `watcher.add` is
      // patched below, and the later request would get the cached result.
      server: { middlewareMode: true, ws: false, preTransformRequests: false },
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

      // The compiler read the replacement, so it is the file watched for the component.
      const watched: string[] = []
      const add = server.watcher.add.bind(server.watcher)
      server.watcher.add = (paths) => {
        watched.push(...[paths].flat().map((path) => normalizePath(path)))
        return add(paths)
      }
      await server.transformRequest('/src/config.component.ts')
      expect(watched).toContain(normalizePath(join(root, 'src/replacements/environment.prod.ts')))
      expect(watched).not.toContain(normalizePath(join(root, 'src/environment.ts')))

      // HMR is keyed by the replacement, the file the component lives in.
      const component = await server.transformRequest('/src/replacements/app.component.prod.ts')
      expect(component?.code).toContain('angular:component-update')
      expect(component?.code).toContain(
        encodeURIComponent('src/replacements/app.component.prod.ts@AppComponent'),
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

  // Without the replacement, a production build has the environment for development.
  it('replaces a file that Vite has in another case', async () => {
    const root = tempRoot()
    const other = join(dirname(root), swapCase(basename(root)))
    if (!existsSync(other)) {
      // The link leads there like the other name, on a disk that ignores case.
      symlinkSync(root, other, 'junction')
      roots.push(other)
      vi.mocked(pathKey).mockImplementation((path) => foldCase(normalizePath(path)))
      onTestFinished(() => void vi.mocked(pathKey).mockReset())
    }
    const code = await buildApp(other, { workspaceRoot: root, fileReplacements }, [], true)
    expect(code).toContain('PROD_ENVIRONMENT')
    expect(code).not.toContain('DEV_ENVIRONMENT')
  })

  // As if only Node is on a disk that ignores case, and not the project.
  it.skipIf(ignoresCase)('keeps a file with the same name in another case', async () => {
    const root = tempRoot()
    writeFileSync(join(root, 'src/Environment.ts'), "export const other = 'OTHER_ENVIRONMENT'\n")
    writeFileSync(
      join(root, 'src/main.ts'),
      "import { environment } from './environment'\nimport { other } from './Environment'\n" +
        'console.log(environment, other)\n',
    )
    vi.mocked(pathKey).mockImplementation((path) => foldCase(normalizePath(path)))
    onTestFinished(() => void vi.mocked(pathKey).mockReset())
    for (const preserveSymlinks of [false, true]) {
      const code = await buildApp(root, { fileReplacements }, [], preserveSymlinks)
      expect(code).toContain('PROD_ENVIRONMENT')
      expect(code).toContain('OTHER_ENVIRONMENT')
    }
  })

  it('keeps the name of a replacement behind a link with `preserveSymlinks`', async () => {
    const root = tempRoot()
    mkdirSync(join(root, 'shared'))
    writeFileSync(
      join(root, 'shared/environment.ts'),
      "import { from } from '../from'\nexport const environment = 'PROD_ENVIRONMENT' + from\n",
    )
    writeFileSync(join(root, 'from.ts'), "export const from = 'FROM_SHARED'\n")
    writeFileSync(join(root, 'src/from.ts'), "export const from = 'FROM_LINK'\n")
    writeFileSync(
      join(root, 'src/main.ts'),
      "import { environment } from './environment'\nconsole.log(environment)\n",
    )
    symlinkSync(join(root, 'shared'), join(root, 'src/linked'), 'junction')
    const replacement = { replace: 'src/environment.ts', with: 'src/linked/environment.ts' }
    const code = await buildApp(root, { fileReplacements: [replacement] }, [], true)
    expect(code).toContain('FROM_LINK')
    expect(code).not.toContain('FROM_SHARED')
  })

  /**
   * What an import of the file with an id leads to in a build of `root`. Vite has the name `nameOf` for
   * the file with a path.
   */
  function resolverOf(
    root: string,
    replacements: Record<string, string>,
    nameOf = (path: string) => normalizePath(realpathSync(path)),
  ) {
    const plugin = fileReplacementsPlugin(replacements)
    const configResolved = plugin.configResolved as (config: object) => void
    configResolved({ command: 'build', root })
    const { handler } = plugin.resolveId as { handler: Function }
    return (id: string): Promise<{ id: string }> => {
      const resolve = async (source: string) => ({
        id: source === './environment' ? id : nameOf(source),
      })
      return handler.call({ resolve }, './environment', undefined, {})
    }
  }

  // On Windows, Vite can have `c:/app` for `C:/App`, or `Z:/app` for a network drive.
  it('names the replacement by the root, or by its real path like the replaced file', async () => {
    const root = normalizePath(tempRoot())
    const real = `${dirname(root)}/real-path`
    const alias = `${dirname(root)}/${swapCase(basename(root))}`
    const native = vi.spyOn(realpathSync, 'native')
    native.mockImplementation((path) =>
      normalizePath(String(path)).replace(root, real).replace(alias, real),
    )
    onTestFinished(() => native.mockRestore())
    vi.mocked(pathKey).mockImplementation((path) => foldCase(normalizePath(path)))
    onTestFinished(() => void vi.mocked(pathKey).mockReset())
    const resolveTo = resolverOf(root, {
      [join(root, 'src/environment.ts')]: join(root, 'src/replacements/environment.prod.ts'),
    })

    const id = await resolveTo(`${root}/src/environment.ts`)
    expect(id).toEqual({ id: `${root}/src/replacements/environment.prod.ts` })
    // As that of a linked library, whose files have their real paths.
    const realId = await resolveTo(`${real}/src/environment.ts`)
    expect(realId).toEqual({ id: `${real}/src/replacements/environment.prod.ts` })
    // An alias can have been made from the working directory, which is typed in yet another case.
    const aliasId = await resolveTo(`${alias}/src/environment.ts`)
    expect(aliasId).toEqual({ id: `${root}/src/replacements/environment.prod.ts` })
  })

  // The target of the link can be spelled like the root, or like the real path. Since Vite 8.4, the name
  // is the real path with the drive letter of the root, on Windows.
  it.each(['typed', 'real'])(
    'names a replacement in a linked package as the link does: %s',
    async (target) => {
      const directory = normalizePath(tempRoot())
      for (const name of ['typed', 'real']) {
        for (const project of ['app', 'lib']) {
          mkdirSync(join(directory, name, project, 'src'), { recursive: true })
          const file = join(directory, name, project, 'package.json')
          writeFileSync(file, JSON.stringify({ name: `@org/${project}` }))
        }
        writeFileSync(join(directory, name, 'lib/src/a.prod.ts'), '')
      }
      // As npm does for all packages of a workspace.
      const packages = join(directory, 'typed/node_modules/@org')
      mkdirSync(packages, { recursive: true })
      for (const project of ['app', 'lib']) {
        symlinkSync(join(directory, target, project), join(packages, project), 'junction')
      }
      const { native } = realpathSync
      const spy = vi.spyOn(realpathSync, 'native')
      spy.mockImplementation((path) =>
        normalizePath(native(String(path))).replace(`${directory}/typed`, `${directory}/real`),
      )
      onTestFinished(() => spy.mockRestore())

      const root = `${directory}/typed/app`
      const replacements = {
        [join(root, 'src/a.ts')]: join(directory, 'typed/lib/src/a.prod.ts'),
        [join(root, 'src/b.ts')]: join(root, 'src/b.prod.ts'),
      }
      const resolveTo = resolverOf(root, replacements)
      expect(await resolveTo(`${root}/src/a.ts`)).toEqual({
        id: `${directory}/${target}/lib/src/a.prod.ts`,
      })
      expect(await resolveTo(`${root}/src/b.ts`)).toEqual({ id: `${root}/src/b.prod.ts` })

      const paths: string[] = []
      const nameOf = (path: string) => `c:/name-${paths.push(path)}`
      const resolveToOther = resolverOf(root, replacements, nameOf)
      for (let round = 0; round < 2; round++) {
        expect(await resolveToOther(`${root}/src/a.ts`)).toEqual({ id: 'c:/name-1' })
      }
      expect(paths).toEqual([`${directory}/typed/node_modules/@org/lib/src/a.prod.ts`])
    },
  )
})
