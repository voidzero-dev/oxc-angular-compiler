/**
 * Builds that run at the same time with the plugins of one `angular()` call: the packages of a
 * tsdown workspace, the formats of a package, several configs of one bundler, two dev servers.
 * What a plugin knows of its project is the build's, not the plugin's.
 */
import {
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

import { rolldown, watch, type InputOptions, type RolldownWatcherEvent } from 'rolldown'
import { dts } from 'rolldown-plugin-dts'
import {
  build,
  createBuilder,
  createServer,
  normalizePath,
  type CustomPayload,
  type InlineConfig,
  type Plugin,
  type Rolldown,
  type ViteDevServer,
} from 'vite'
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest'

import { angular } from '../vite-plugin/index.js'

/** What only a build of its own package has: `@/*` and `@angular/core` differ. */
interface Package {
  root: string
  name: string
  angular: string
}

let workspace: string
let packages: Package[]

beforeAll(() => {
  workspace = realpathSync.native(mkdtempSync(join(tmpdir(), 'parallel-builds-')))
  packages = [
    { name: 'one', angular: '21.2.17' },
    { name: 'two', angular: '22.3.3' },
    { name: 'three', angular: '20.3.1' },
  ].map((pkg) => ({ ...pkg, root: join(workspace, pkg.name) }))
  for (const { root, name, angular } of packages) {
    const files = {
      'package.json': JSON.stringify({ name, version: '1.0.0', type: 'module' }),
      'node_modules/@angular/core/package.json': JSON.stringify({
        name: '@angular/core',
        version: angular,
      }),
      'tsconfig.json': JSON.stringify({
        compilerOptions: {
          target: 'ES2022',
          module: 'preserve',
          moduleResolution: 'bundler',
          strict: true,
          declaration: true,
          experimentalDecorators: true,
          skipLibCheck: true,
          types: [],
          paths: { '@/*': ['./src/*'] },
        },
      }),
      'src/prefix.ts': `export const PREFIX = '${name}' as const;\n`,
      'src/public-api.ts': `import { Component } from '@angular/core';
import { PREFIX } from '@/prefix';
@Component({ selector: \`\${PREFIX}-button\`, templateUrl: './a.html', styles: 'b { color: red }' })
export class Button {}
`,
      'src/a.html': `<b>${name}</b>`,
      'index.html': '<script type="module" src="/src/public-api.ts"></script>',
    }
    for (const [file, content] of Object.entries(files)) {
      mkdirSync(dirname(join(root, file)), { recursive: true })
      writeFileSync(join(root, file), content)
    }
  }
})
afterAll(() => rmSync(workspace, { recursive: true, force: true, maxRetries: 5 }))

const external: InputOptions['external'] = [/^@angular\//, 'tslib']
const library = () => angular({ compilationMode: 'partial' })

/** The project that the text of a library's files is from. */
function madeFor(output: { fileName: string; code?: string; source?: unknown }[]) {
  const text = output.map((file) => file.code ?? String(file.source)).join('\n')
  const all = (pattern: RegExp) => [...new Set([...text.matchAll(pattern)].map(([, x]) => x))]
  return {
    selector: all(/selector: "(.*?)-button"/g),
    declared: all(/ɵɵComponentDeclaration<Button, "(.*?)-button"/g),
    template: all(/<b>(.*?)<\/b>/g),
    version: all(/\bversion: "(.*?)"/g),
  }
}

const expectedOf = ({ name, angular }: Package, declared = true) => ({
  selector: [name],
  declared: declared ? [name] : [],
  template: [name],
  version: [angular],
})

/** Runs `run` for all packages at once, `rounds` times, which start in another order. */
async function together<T>(rounds: number, run: (pkg: Package) => Promise<T>): Promise<T[][]> {
  const results: T[][] = []
  for (let round = 0; round < rounds; round++) {
    const order = packages.map((_, i) => (i + round) % packages.length)
    const running: Promise<T>[] = []
    for (const i of order) running[i] = run(packages[i]!)
    results.push(await Promise.all(running))
  }
  return results
}

describe('Rolldown builds that share the plugins', () => {
  const inputOf = (root: string, plugins: InputOptions['plugins']): InputOptions => ({
    input: { index: join(root, 'src/public-api.ts') },
    cwd: root,
    external,
    plugins: [plugins, dts({ cwd: root })],
  })

  it('are each of their own project', async () => {
    const plugins = library()
    const rounds = await together(10, async ({ root }) => {
      const bundle = await rolldown(inputOf(root, plugins))
      const { output } = await bundle.generate({ format: 'es' })
      await bundle.close()
      return madeFor(output)
    })
    for (const results of rounds) expect(results).toEqual(packages.map((pkg) => expectedOf(pkg)))
  }, 120_000)

  it('are so with a copy of the plugins, too', async () => {
    const plugins = library().map((plugin) => ({ ...plugin }))
    const rounds = await together(3, async ({ root }) => {
      const bundle = await rolldown(inputOf(root, [plugins]))
      const { output } = await bundle.generate({ format: 'es' })
      await bundle.close()
      return madeFor(output)
    })
    for (const results of rounds) expect(results).toEqual(packages.map((pkg) => expectedOf(pkg)))
  }, 120_000)

  it('have the options of their own output', async () => {
    // An app: `minifyComponentStyles` follows the `minify` of the output.
    const root = packages[0]!.root
    for (let round = 0; round < 5; round++) {
      const bundle = await rolldown({ ...inputOf(root, angular()), plugins: angular() })
      const outputs = await Promise.all(
        [true, false, true].map((minify) => bundle.generate({ format: 'es', minify })),
      )
      await bundle.close()
      expect(outputs.map(({ output }) => output[0].code.includes('b[_ngcontent-%COMP%]{'))).toEqual(
        [true, false, true],
      )
    }
  }, 60_000)

  it('are watched as projects of their own', async () => {
    const plugins = library()
    const watcher = watch(
      packages.map(({ root, name }) => ({
        ...inputOf(root, plugins),
        output: { dir: join(workspace, 'out', name) },
      })),
    )
    try {
      await new Promise<void>((done, reject) => {
        watcher.on('event', (event: RolldownWatcherEvent) => {
          if (event.code === 'ERROR') reject(event.error)
          if (event.code === 'END') done()
        })
      })
      for (const pkg of packages) {
        const dir = join(workspace, 'out', pkg.name)
        const output = readdirSync(dir).map((fileName) => ({
          fileName,
          code: readFileSync(join(dir, fileName), 'utf8'),
        }))
        expect(madeFor(output)).toEqual(expectedOf(pkg))
      }
    } finally {
      await watcher.close()
    }
  }, 60_000)
})

describe('tsdown builds that share the plugins', () => {
  type Hooks = {
    tsdownConfig?: (config: object) => unknown
    tsdownConfigResolved?: (config: object) => unknown
  }
  interface TsdownConfig {
    plugins: Plugin[]
    inputOptions?: (options: InputOptions, format: string, context: object) => Promise<InputOptions>
  }

  /**
   * One package as tsdown 0.23 builds it: the plugins of the workspace's config are in the config
   * of each package, which has the hook `tsdownConfig` once and `tsdownConfigResolved` per format.
   */
  async function runTsdown(
    root: string,
    plugins: Plugin[],
    formats: { esm: boolean; cjs: boolean },
  ) {
    const config: TsdownConfig = { plugins: [...plugins] }
    for (const plugin of config.plugins) await (plugin as Hooks).tsdownConfig?.(config)
    const resolved = Object.entries(formats).map(([format, dts]) => ({ ...config, format, dts }))
    for (const format of resolved) {
      for (const plugin of format.plugins) await (plugin as Hooks).tsdownConfigResolved?.(format)
    }
    const buildFormat = async (format: (typeof resolved)[number], cjsDts: boolean) => {
      const own = { name: 'tsdown:shebang' }
      const emitsDts = format.dts && (format.format === 'esm' || cjsDts)
      const options: InputOptions = {
        input: { index: join(root, 'src/public-api.ts') },
        cwd: root,
        external,
        plugins: [
          ...(emitsDts ? dts({ cwd: root, dtsOnly: cjsDts }) : []),
          own,
          ...(cjsDts ? [] : format.plugins),
        ],
      }
      const context = { cjsDts, config: format }
      const input = (await format.inputOptions?.(options, format.format, context)) ?? options
      const bundle = await rolldown(input)
      const { output } = await bundle.generate({ format: 'es' })
      await bundle.close()
      return output
    }
    const outputs = await Promise.all(
      resolved.flatMap((format) => [
        buildFormat(format, false),
        ...(format.format === 'cjs' && format.dts ? [buildFormat(format, true)] : []),
      ]),
    )
    return outputs.flat() as { fileName: string; code?: string; source?: unknown }[]
  }

  it('are each of their own package', async () => {
    const plugins = library()
    const rounds = await together(6, async ({ root }) =>
      madeFor(await runTsdown(root, plugins, { esm: true, cjs: true })),
    )
    for (const results of rounds) expect(results).toEqual(packages.map((pkg) => expectedOf(pkg)))
  }, 120_000)

  it('replace files by the declarations of their own format', async () => {
    const [{ root }] = packages as [Package]
    const plugins = angular({
      workspaceRoot: root,
      fileReplacements: [{ replace: 'src/a.ts', with: 'src/b.ts' }],
    })
    writeFileSync(join(root, 'src/a.ts'), "export const a = 'original'\n")
    writeFileSync(join(root, 'src/b.ts'), "export const a = 'replacement'\n")
    const config = { plugins }
    const resolved = [true, false].map((dts) => ({ ...config, dts }))
    for (const format of resolved) {
      for (const plugin of format.plugins) await (plugin as Hooks).tsdownConfigResolved?.(format)
    }
    const code = await Promise.all(
      resolved.map(async (format) => {
        const bundle = await rolldown({ input: join(root, 'src/a.ts'), plugins: format.plugins })
        const { output } = await bundle.generate()
        await bundle.close()
        return output[0].code
      }),
    )
    // Not in a build that emits declarations, which are of the original files.
    expect(code.map((text) => /original|replacement/.exec(text)?.[0])).toEqual([
      'original',
      'original',
    ])
  }, 60_000)
})

describe('Vite projects that share the plugins', () => {
  const configOf = ({ root }: Package, plugins: Plugin[]): InlineConfig => ({
    root,
    configFile: false,
    logLevel: 'silent',
    plugins: [plugins],
    build: {
      write: false,
      minify: false,
      lib: { entry: 'src/public-api.ts', formats: ['es', 'cjs'], fileName: 'index' },
      rolldownOptions: { external },
    },
  })

  it('are built as projects of their own', async () => {
    const plugins = library()
    const rounds = await together(6, async (pkg) => {
      const results = (await build(configOf(pkg, plugins))) as Rolldown.RolldownOutput[]
      return madeFor(results.flatMap(({ output }) => output))
    })
    for (const results of rounds) {
      expect(results).toEqual(packages.map((pkg) => expectedOf(pkg, false)))
    }
  }, 120_000)

  it('are served as projects of their own', async () => {
    const core = pathToFileURL(fileURLToPath(import.meta.resolve('@angular/core'))).href
    const installedCore: Plugin = {
      name: 'installed-core',
      enforce: 'pre',
      resolveId: (id) => (id === '@angular/core' ? { id: core, external: true } : null),
    }
    const plugins = [installedCore, angular({ zoneless: true })]
    const servers = await Promise.all(
      packages.map(({ root }) =>
        createServer({
          root,
          configFile: false,
          logLevel: 'silent',
          cacheDir: join(root, '.vite'),
          plugins,
          optimizeDeps: { noDiscovery: true },
          resolve: { tsconfigPaths: true },
          server: { host: '127.0.0.1', port: 0, ws: false, watch: null },
        }),
      ),
    )
    try {
      await Promise.all(servers.map((server) => server.listen()))
      const get = async (server: ViteDevServer, url: string) =>
        (await fetch(new URL(url, server.resolvedUrls!.local[0]))).text()
      const codes = await Promise.all(servers.map((server) => get(server, '/src/public-api.ts')))
      expect(codes.map((code) => /selectors: \[\["(.*?)-button"\]\]/.exec(code)?.[1])).toEqual(
        packages.map(({ name }) => name),
      )

      const sent = servers.map((server) => vi.spyOn(server.environments.client.hot, 'send'))
      const template = join(packages[1]!.root, 'src/a.html')
      writeFileSync(template, '<b>two</b> is new')
      servers[1]!.watcher.emit('change', normalizePath(template))
      const { id, timestamp } = await vi.waitFor(() => {
        const [message] = sent[1]!.mock.calls[0] as unknown as [CustomPayload]
        expect(message).toMatchObject({ event: 'angular:component-update' })
        return message.data
      }, 10_000)
      const url = `/@ng/component?c=${id}&t=${timestamp}`
      const updates = [await get(servers[0]!, url), await get(servers[1]!, url)]
      expect(updates).toEqual(['', expect.stringContaining('is new')])
      expect(sent[0]).not.toHaveBeenCalled()
    } finally {
      await Promise.all(servers.map((server) => server.close()))
    }
  }, 60_000)

  describe('and have an index.html with a nonce', () => {
    /** Vite adds the nonce of `html.cspNonce` itself, but only in the second project. */
    const configsOf = (plugins: Plugin[]): InlineConfig[] =>
      [undefined, 'vite'].map((cspNonce, index) => {
        const { root, name } = packages[index]!
        const page = `<app-root ngCspNonce="${name}"></app-root><script type="module" src="/main.js"></script>`
        writeFileSync(join(root, 'index.html'), `<html><body>${page}</body></html>`)
        writeFileSync(join(root, 'main.js'), `console.log('${name}')`)
        return { root, configFile: false, logLevel: 'silent', plugins, html: { cspNonce } }
      })
    const noncesOf = (html: string) => [
      ...new Set(
        Array.from(html.matchAll(/<script\b[^>]*>/g), ([tag]) => / nonce="(.*?)"/.exec(tag)?.[1]),
      ),
    ]
    const expected = [['one'], ['vite']]

    // Whichever starts last.
    it.each([
      [0, 1],
      [1, 0],
    ])('serve it as the one of their project (%i, %i)', async (...order) => {
      const configs = configsOf(angular())
      const servers: ViteDevServer[] = []
      try {
        for (const index of order) {
          servers[index] = await createServer({
            ...configs[index],
            appType: 'custom',
            optimizeDeps: { noDiscovery: true, include: [] },
            server: { middlewareMode: true, ws: false, watch: null },
          })
        }
        const pages = servers.map((server) =>
          server.transformIndexHtml(
            '/index.html',
            readFileSync(join(server.config.root, 'index.html'), 'utf-8'),
          ),
        )
        expect((await Promise.all(pages)).map(noncesOf)).toEqual(expected)
      } finally {
        await Promise.all(servers.map((server) => server?.close()))
      }
    })

    it('build it as the one of their project', async () => {
      const outputs = (await Promise.all(
        configsOf(angular()).map((config) => build({ ...config, build: { write: false } })),
      )) as Rolldown.RolldownOutput[]
      const pages = outputs.map(({ output }) => {
        const page = output.find(({ fileName }) => fileName === 'index.html')
        return String((page as Rolldown.OutputAsset).source)
      })
      expect(pages.map(noncesOf)).toEqual(expected)
    })
  })

  it('share it for the environments of one app build', async () => {
    // Vite resolves the config again for each environment, with the same plugins.
    const { root } = packages[0]!
    const starts: string[] = []
    const plugins = angular()
    for (const config of [{}, { builder: { sharedPlugins: true } }]) {
      const builder = await createBuilder({
        ...configOf(packages[0]!, plugins),
        ...config,
        environments: {
          client: { build: { outDir: join(root, 'dist/client') } },
          ssr: { build: { outDir: join(root, 'dist/server'), ssr: 'src/public-api.ts' } },
        },
      })
      const outputs = await Promise.all(
        Object.values(builder.environments).map((environment) => builder.build(environment)),
      )
      const files = outputs.flatMap((output) => output as Rolldown.RolldownOutput)
      starts.push(...files.map(({ output }) => /selectors: \[\["(.*?)-/.exec(output[0].code)![1]!))
    }
    expect(starts).toEqual(Array(starts.length).fill('one'))
  }, 60_000)
})
