/**
 * JIT mode loads `@angular/compiler` before any app code, as the Angular CLI
 * does for `aot: false` (`polyfills.unshift('@angular/compiler')`).
 *
 * - Every app module the transform sees starts with an import of
 *   `virtual:@oxc-angular/jit-compiler`, compiled or not, with its source map
 *   shifted by one line; a shebang stays first, and leading pragma comments
 *   and a directive prologue stay before it. `node_modules`, AOT and partial
 *   (library) output are left as they are.
 * - A build evaluates a partial library (`linkerExclude`) that a component
 *   imports: its `ɵɵngDeclare*` calls find the compiler, also when modules
 *   are treated as side-effect free.
 * - The compiler is resolved from Vite's root: a shared component in a sibling
 *   package without `@angular/compiler` builds. Without one, the build names
 *   the option and the package.
 * - In dev, the compiler is prebundled from the start, and the virtual module
 *   imports that prebundled copy.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { pathToFileURL } from 'node:url'

import {
  build,
  createServer,
  normalizePath,
  resolveConfig,
  transformWithOxc,
  type Plugin,
  type Rolldown,
} from 'vite'
import { afterAll, describe, expect, it } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'

const VIRTUAL_IMPORT = "import 'virtual:@oxc-angular/jit-compiler';"

const roots: string[] = []
afterAll(() => roots.forEach((root) => rmSync(root, { recursive: true, force: true })))

function tempRoot(prefix: string): string {
  // realpath.native: macOS /var -> /private/var, as Vite reports ids.
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), `oxc-angular-jit-${prefix}-`)))
  roots.push(root)
  return root
}

function write(file: string, content: string) {
  mkdirSync(dirname(file), { recursive: true })
  writeFileSync(file, content)
}

const require = createRequire(import.meta.url)
const packageDir = (name: string, from = require) =>
  realpathSync.native(dirname(from.resolve(`${name}/package.json`)))
const CORE = packageDir('@angular/core')
const COMPILER = packageDir('@angular/compiler')
// JIT output imports `__decorate` from tslib, a dependency of @angular/core.
const TSLIB = realpathSync.native(
  dirname(createRequire(join(CORE, 'package.json')).resolve('tslib')),
)

/** Links the real packages into `dir/node_modules`, as pnpm does. */
function linkPackages(dir: string, packages: Record<string, string>) {
  for (const [name, target] of Object.entries(packages)) {
    const link = join(dir, 'node_modules', name)
    mkdirSync(dirname(link), { recursive: true })
    // 'junction': a directory link that Windows creates without admin rights.
    symlinkSync(target, link, 'junction')
  }
}

// ---------------------------------------------------------------------------
// transform
// ---------------------------------------------------------------------------

function mainPlugin(options: PluginOptions): Plugin {
  const plugin = angular(options).find((candidate) => candidate.name === '@oxc-angular/vite')
  if (!plugin) throw new Error('Failed to find @oxc-angular/vite plugin')
  return plugin
}

async function setup(options: PluginOptions, root: string): Promise<Plugin> {
  const plugin = mainPlugin(options)
  await (plugin.config as Function).call({}, {}, { command: 'build', mode: 'production' })
  const resolved = await resolveConfig({ configFile: false, root, logLevel: 'silent' }, 'build')
  await (plugin.configResolved as Function).call({}, resolved)
  return plugin
}

async function transform(plugin: Plugin, code: string, id: string) {
  const errors: string[] = []
  const hook = plugin.transform as { handler: Function }
  const result = (await hook.handler.call(
    {
      error: (message: string) => errors.push(message),
      warn() {},
      addWatchFile() {},
    },
    code,
    normalizePath(id),
  )) as { code: string; map: string | null } | undefined
  expect(errors).toEqual([])
  return result
}

const BASE64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/'

/** The decoded segments of `mappings`: per generated line, [column, source, line, column]. */
function decodeMappings(mappings: string): number[][][] {
  const state = [0, 0, 0, 0]
  return mappings.split(';').map((line) => {
    state[0] = 0
    if (!line) return []
    return line.split(',').map((segment) => {
      const fields: number[] = []
      let value = 0
      let shift = 0
      for (const char of segment) {
        const digit = BASE64.indexOf(char)
        value += (digit & 31) << shift
        if (digit & 32) {
          shift += 5
        } else {
          fields.push(value & 1 ? -(value >>> 1) : value >>> 1)
          value = 0
          shift = 0
        }
      }
      return fields.map((delta, i) => (state[i] += delta))
    })
  })
}

/** The original 0-based [line, column] of a generated position (the segment at or before it). */
function originalPosition(map: string, line: number, column: number): [number, number] | undefined {
  const segments = decodeMappings(JSON.parse(map).mappings)[line] ?? []
  const segment = segments.filter((s) => s[0] <= column && s.length >= 4).at(-1)
  return segment && [segment[2], segment[3]]
}

/** The 0-based [line, column] of `needle` in `code`. */
function positionOf(code: string, needle: string): [number, number] {
  const lines = code.split('\n')
  const line = lines.findIndex((text) => text.includes(needle))
  expect(line, `${needle} in the code`).toBeGreaterThanOrEqual(0)
  return [line, lines[line].indexOf(needle)]
}

describe('JIT transform', () => {
  const root = tempRoot('transform')
  const component = `import { Component } from '@angular/core';

@Component({ selector: 'app-root', template: '<p>a</p>' })
export class AppComponent {
  title = 'app';
}
`

  it('starts a compiled file with the compiler import, its map one line down', async () => {
    const plugin = await setup({ jit: true, liveReload: false }, root)
    const result = await transform(plugin, component, join(root, 'src/app.component.ts'))

    expect(result!.code.split('\n')[0]).toBe(VIRTUAL_IMPORT)
    expect(result!.code.split('\n').filter((line) => line === VIRTUAL_IMPORT)).toHaveLength(1)
    expect(JSON.parse(result!.map!).mappings).toMatch(/^;/)
    // `title` keeps its original position.
    const [line, column] = positionOf(result!.code, 'title')
    expect(originalPosition(result!.map!, line, column)).toEqual(positionOf(component, 'title'))
  })

  it('starts an undecorated app module with it too, mapped to the unchanged source', async () => {
    const appConfig = `import { ApplicationConfig } from '@angular/core';

export const appConfig: ApplicationConfig = { providers: [] };
`
    const plugin = await setup({ jit: true, liveReload: false }, root)
    const result = await transform(plugin, appConfig, join(root, 'src/app.config.ts'))

    expect(result!.code).toBe(`${VIRTUAL_IMPORT}\n${appConfig}`)
    const map = JSON.parse(result!.map!)
    expect(map.sources).toEqual([normalizePath(join(root, 'src/app.config.ts'))])
    expect(map.mappings).toMatch(/^;/)
    const [line, column] = positionOf(result!.code, 'providers')
    expect(originalPosition(result!.map!, line, column)).toEqual(positionOf(appConfig, 'providers'))
  })

  it('keeps a shebang first and a directive prologue a prologue', async () => {
    const plugin = await setup({ jit: true, liveReload: false }, root)
    const script = "#!/usr/bin/env node\n'use strict';\nconsole.log(1);\n"
    const result = await transform(plugin, script, join(root, 'src/cli.ts'))

    expect(result!.code).toBe(
      `#!/usr/bin/env node\n'use strict';\n${VIRTUAL_IMPORT}\nconsole.log(1);\n`,
    )
    expect(originalPosition(result!.map!, 0, 2)).toEqual([0, 2])
    expect(originalPosition(result!.map!, 1, 0)).toEqual([1, 0])
    expect(originalPosition(result!.map!, 3, 8)).toEqual([2, 8])
  })

  it('keeps leading pragma comments before it, where the JSX transform reads them', async () => {
    const plugin = await setup({ jit: true, liveReload: false }, root)
    const source =
      '/**\n * @jsxImportSource preact\n */\n// @jsxFrag Fragment\nexport const a = <div />;\n'
    const result = await transform(plugin, source, join(root, 'src/view.tsx'))

    expect(result!.code).toBe(
      `/**\n * @jsxImportSource preact\n */\n// @jsxFrag Fragment\n${VIRTUAL_IMPORT}\nexport const a = <div />;\n`,
    )
    expect(originalPosition(result!.map!, 5, 13)).toEqual([4, 13])
    const jsx = await transformWithOxc(result!.code, 'view.tsx', { jsx: { runtime: 'automatic' } })
    expect(jsx.code).toContain('preact/jsx-runtime')

    // Code after the end of a comment: the import goes before the comment.
    const inline = '/* a\n */ export const b = 1;\n'
    expect((await transform(plugin, inline, join(root, 'src/inline.ts')))!.code).toBe(
      `${VIRTUAL_IMPORT}\n${inline}`,
    )
  })

  it('leaves node_modules, declaration files, AOT and partial output without it', async () => {
    const jit = await setup({ jit: true, liveReload: false }, root)
    expect(await transform(jit, component, join(root, 'node_modules/lib/x.component.ts'))).toBe(
      undefined,
    )
    expect(
      await transform(jit, 'export declare const a: number;\n', join(root, 'src/a.d.ts')),
    ).toBe(undefined)

    for (const options of [
      { liveReload: false },
      { jit: true, liveReload: false, compilationMode: 'partial' as const },
    ]) {
      const plugin = await setup(options, root)
      const compiled = await transform(plugin, component, join(root, 'src/app.component.ts'))
      expect(compiled!.code).not.toContain('jit-compiler')
      expect(compiled!.code).not.toContain('@angular/compiler')
      expect(
        await transform(plugin, 'export const a = 1;\n', join(root, 'src/plain.ts')),
      ).toBeUndefined()
    }
  })

  it('prebundles the compiler in dev only for JIT apps', async () => {
    const include = async (options: PluginOptions) =>
      (await (mainPlugin(options).config as Function)({}, { command: 'serve' })).optimizeDeps
        .include
    expect(await include({ jit: true })).toContain('@angular/compiler')
    expect(await include({})).not.toContain('@angular/compiler')
    expect(await include({ jit: true, compilationMode: 'partial' })).not.toContain(
      '@angular/compiler',
    )
  })
})

// ---------------------------------------------------------------------------
// Vite build and dev server
// ---------------------------------------------------------------------------

/** A library left partial (`linkerExclude`): its pipe declaration runs at module evaluation. */
const PARTIAL_LIBRARY = `import * as i0 from '@angular/core';

class UiPipe {
  transform(value) { return value; }
  static ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "21.0.0", ngImport: i0, type: UiPipe, deps: [], target: i0.ɵɵFactoryTarget.Pipe });
  static ɵpipe = i0.ɵɵngDeclarePipe({ minVersion: "14.0.0", version: "21.0.0", ngImport: i0, type: UiPipe, isStandalone: true, name: "ui" });
}

export { UiPipe };
`

/** An app whose component imports the partial library `ui`. */
function partialLibraryApp(): string {
  const root = tempRoot('partial')
  linkPackages(root, { '@angular/core': CORE, '@angular/compiler': COMPILER, tslib: TSLIB })
  write(join(root, 'package.json'), JSON.stringify({ type: 'module' }))
  write(
    join(root, 'node_modules/ui/package.json'),
    JSON.stringify({ name: 'ui', type: 'module', exports: { '.': './fesm2022/ui.mjs' } }),
  )
  write(join(root, 'node_modules/ui/fesm2022/ui.mjs'), PARTIAL_LIBRARY)
  write(
    join(root, 'src/main.ts'),
    "import { AppComponent } from './app.component';\n\nexport const app = AppComponent;\n",
  )
  write(
    join(root, 'src/app.component.ts'),
    `import { Component } from '@angular/core';
import { UiPipe } from 'ui';

@Component({ selector: 'app-root', template: '{{ 1 | ui }}', imports: [UiPipe] })
export class AppComponent {}
`,
  )
  return root
}

async function buildApp(
  root: string,
  options: PluginOptions = {},
  rolldownOptions: Rolldown.InputOptions = {},
): Promise<string> {
  const output = (await build({
    root,
    configFile: false,
    logLevel: 'silent',
    plugins: [angular({ jit: true, liveReload: false, ...options })],
    build: {
      write: false,
      minify: false,
      rolldownOptions: {
        input: join(root, 'src/main.ts'),
        preserveEntrySignatures: 'strict',
        ...rolldownOptions,
      },
    },
  })) as Rolldown.RolldownOutput
  const entry = output.output.find((chunk) => chunk.type === 'chunk' && chunk.isEntry)
  return (entry as Rolldown.OutputChunk).code
}

/** Runs the bundle in Node and returns its exports. */
async function evaluate(root: string, code: string): Promise<Record<string, unknown>> {
  const file = join(root, `bundle-${Date.now()}.mjs`)
  writeFileSync(file, code)
  return import(pathToFileURL(file).href)
}

describe('JIT build', () => {
  it('runs the partial declarations of a library that a component imports', async () => {
    const root = partialLibraryApp()
    const code = await buildApp(root, { linkerExclude: ['ui'] })

    expect(code).toContain('ɵɵngDeclarePipe({')
    // Throws "JIT compiler unavailable" if the declarations run first.
    const exports = await evaluate(root, code)
    expect(typeof exports.app).toBe('function')
    // The compiler publishes its facade before the library's declarations run.
    expect(code.indexOf('publishFacade(')).toBeGreaterThan(-1)
    expect(code.lastIndexOf('publishFacade(')).toBeLessThan(code.indexOf('static ɵpipe ='))
  }, 60_000)

  it('keeps the compiler when the build treats modules as side-effect free', async () => {
    const root = partialLibraryApp()
    const code = await buildApp(
      root,
      { linkerExclude: ['ui'] },
      { treeshake: { moduleSideEffects: false } },
    )

    expect(code).toContain('publishFacade(')
    const exports = await evaluate(root, code)
    expect(typeof exports.app).toBe('function')
  }, 60_000)

  it('resolves the compiler from the root for a component in a sibling package', async () => {
    // A pnpm workspace: `shared` depends on @angular/core only; the app on the compiler too.
    const workspace = tempRoot('workspace')
    const app = join(workspace, 'app')
    const shared = join(workspace, 'shared')
    linkPackages(app, { '@angular/core': CORE, '@angular/compiler': COMPILER, tslib: TSLIB })
    linkPackages(shared, { '@angular/core': CORE, tslib: TSLIB })
    linkPackages(app, { shared })
    write(join(app, 'package.json'), JSON.stringify({ type: 'module' }))
    write(
      join(shared, 'package.json'),
      JSON.stringify({ name: 'shared', type: 'module', exports: { '.': './src/card.ts' } }),
    )
    write(
      join(shared, 'src/card.ts'),
      `import { Component } from '@angular/core';

@Component({ selector: 'shared-card', template: '<p>card</p>' })
export class CardComponent {}
`,
    )
    write(
      join(app, 'src/main.ts'),
      "import { CardComponent } from 'shared';\n\nexport const card = CardComponent;\n",
    )

    const code = await buildApp(app)
    expect(code).toContain('publishFacade(')
    const exports = await evaluate(app, code)
    expect(typeof exports.card).toBe('function')
  }, 60_000)

  it('names the jit option and the package when the root has no compiler', async () => {
    const root = tempRoot('no-compiler')
    linkPackages(root, { '@angular/core': CORE, tslib: TSLIB })
    write(join(root, 'package.json'), JSON.stringify({ type: 'module' }))
    write(join(root, 'src/main.ts'), 'export const a = 1;\n')

    await expect(buildApp(root)).rejects.toThrow(/`jit` option needs `@angular\/compiler`/)
  }, 60_000)
})

describe('JIT dev server', () => {
  it('imports the prebundled compiler, prebundled from the start', async () => {
    const root = partialLibraryApp()
    const server = await createServer({
      root,
      configFile: false,
      logLevel: 'silent',
      cacheDir: join(root, '.vite'),
      server: { middlewareMode: true, ws: false },
      plugins: [angular({ jit: true, liveReload: false })],
    })
    try {
      const environment = server.environments.client
      // From the include, before any request.
      expect(Object.keys(environment.depsOptimizer!.metadata.discovered)).toContain(
        '@angular/compiler',
      )
      const main = await environment.transformRequest('/src/main.ts')
      expect(main!.code.split('\n')[0]).toBe(
        'import "/@id/__x00__virtual:@oxc-angular/jit-compiler";',
      )
      const virtual = await environment.transformRequest('\0virtual:@oxc-angular/jit-compiler')
      expect(virtual!.code).toMatch(/^import "[^"]*\/\.vite\/deps\/@angular_compiler\.js\?v=\w+";/)
    } finally {
      await server.close()
    }
  }, 60_000)
})
