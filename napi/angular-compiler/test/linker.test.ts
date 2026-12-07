import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { build, createServer, type Rolldown } from 'vite'
import { afterAll, describe, it, expect } from 'vitest'

import { linkAngularPackageSync, type AngularVersion } from '../index.js'
import { angularLinkerPlugin } from '../vite-plugin/angular-linker-plugin.js'
import { angular, type PluginOptions } from '../vite-plugin/index.js'

/**
 * Minimal Angular partial declaration fixtures that simulate the structure
 * of FESM bundle files (including Angular 21+ chunk files).
 * Uses actual Unicode ɵ (U+0275) characters as they appear in real Angular packages.
 */
const INJECTABLE_CHUNK = `
import * as i0 from '@angular/core';

class PlatformLocation {
  historyGo(relativePosition) {
    throw new Error('Not implemented');
  }
  static \u0275fac = i0.\u0275\u0275ngDeclareFactory({
    minVersion: "12.0.0",
    version: "21.0.0",
    ngImport: i0,
    type: PlatformLocation,
    deps: [],
    target: i0.\u0275\u0275FactoryTarget.Injectable
  });
  static \u0275prov = i0.\u0275\u0275ngDeclareInjectable({
    minVersion: "12.0.0",
    version: "21.0.0",
    ngImport: i0,
    type: PlatformLocation,
    providedIn: "platform",
    useClass: undefined
  });
}

export { PlatformLocation };
`

const NG_MODULE_CHUNK = `
import * as i0 from '@angular/core';

class CommonModule {
  static \u0275fac = i0.\u0275\u0275ngDeclareFactory({
    minVersion: "12.0.0",
    version: "21.0.0",
    ngImport: i0,
    type: CommonModule,
    deps: [],
    target: i0.\u0275\u0275FactoryTarget.NgModule
  });
  static \u0275mod = i0.\u0275\u0275ngDeclareNgModule({
    minVersion: "14.0.0",
    version: "21.0.0",
    ngImport: i0,
    type: CommonModule,
    imports: [],
    exports: []
  });
  static \u0275inj = i0.\u0275\u0275ngDeclareInjector({
    minVersion: "12.0.0",
    version: "21.0.0",
    ngImport: i0,
    type: CommonModule
  });
}

export { CommonModule };
`

const PIPE_CHUNK = `
import * as i0 from '@angular/core';

class AsyncPipe {
  constructor(ref) {
    this._ref = ref;
  }
  static \u0275fac = i0.\u0275\u0275ngDeclareFactory({
    minVersion: "12.0.0",
    version: "21.0.0",
    ngImport: i0,
    type: AsyncPipe,
    deps: [{ token: i0.ChangeDetectorRef }],
    target: i0.\u0275\u0275FactoryTarget.Pipe
  });
  static \u0275pipe = i0.\u0275\u0275ngDeclarePipe({
    minVersion: "14.0.0",
    version: "21.0.0",
    ngImport: i0,
    type: AsyncPipe,
    isStandalone: false,
    name: "async",
    pure: false
  });
}

export { AsyncPipe };
`

describe('Angular linker - chunk file linking', () => {
  it('should link \u0275\u0275ngDeclareFactory and \u0275\u0275ngDeclareInjectable', () => {
    const result = linkAngularPackageSync(
      INJECTABLE_CHUNK,
      'node_modules/@angular/common/fesm2022/_platform_location-chunk.mjs',
    )

    expect(result.linked).toBe(true)
    expect(result.code).not.toContain('\u0275\u0275ngDeclare')
  })

  it('should link \u0275\u0275ngDeclareNgModule and \u0275\u0275ngDeclareInjector', () => {
    const result = linkAngularPackageSync(
      NG_MODULE_CHUNK,
      'node_modules/@angular/common/fesm2022/_common_module-chunk.mjs',
    )

    expect(result.linked).toBe(true)
    expect(result.code).not.toContain('\u0275\u0275ngDeclare')
  })

  it('should link \u0275\u0275ngDeclarePipe', () => {
    const result = linkAngularPackageSync(
      PIPE_CHUNK,
      'node_modules/@angular/common/fesm2022/_pipes-chunk.mjs',
    )

    expect(result.linked).toBe(true)
    expect(result.code).not.toContain('\u0275\u0275ngDeclare')
  })

  it('should link through the Vite plugin when \u0275 is written as an escape', async () => {
    // esbuild's default `--charset=ascii` minify writes `ɵ` in identifiers as `\u0275`.
    const code = PIPE_CHUNK.replaceAll('\u0275', '\\u0275')
    const plugin = angularLinkerPlugin() as any
    const result = await plugin.transform.handler.call(
      {},
      code,
      'node_modules/@angular/common/fesm2022/_pipes-chunk.mjs',
    )

    expect(result?.code).toContain('definePipe')
    expect(result.code).not.toContain('ngDeclare')
  })

  it('should return linked: false for files without declarations', () => {
    const code = `
      export function helper() { return 42; }
    `
    const result = linkAngularPackageSync(
      code,
      'node_modules/@angular/common/fesm2022/_utils-chunk.mjs',
    )

    expect(result.linked).toBe(false)
  })
})

describe('Linker transform filter matching', () => {
  // The transform hook's filter from angular-linker-plugin.ts.
  const filter = (angularLinkerPlugin() as any).transform.filter.id as RegExp

  function matches(id: string) {
    return filter.test(id)
  }

  it('should match standard Angular FESM files', () => {
    expect(matches('node_modules/@angular/common/fesm2022/common.mjs')).toBe(true)
  })

  it('should match chunk files', () => {
    expect(matches('node_modules/@angular/common/fesm2022/_platform_location-chunk.mjs')).toBe(true)
  })

  it('should match absolute paths', () => {
    expect(
      matches(
        '/Users/dev/project/node_modules/@angular/common/fesm2022/_platform_location-chunk.mjs',
      ),
    ).toBe(true)
  })

  it('should match paths with Vite query strings', () => {
    expect(matches('node_modules/@angular/common/fesm2022/common.mjs?v=abc123')).toBe(true)
  })

  it('should match chunk files with Vite query strings', () => {
    expect(
      matches('node_modules/@angular/common/fesm2022/_platform_location-chunk.mjs?v=df7b0864'),
    ).toBe(true)
  })

  it('should match Windows-style backslash paths', () => {
    expect(matches('node_modules\\@angular\\common\\fesm2022\\common.mjs')).toBe(true)
  })

  it('should match .js and .cjs files', () => {
    expect(matches('node_modules/@ngrx/store/fesm2022/ngrx-store.js')).toBe(true)
    expect(matches('node_modules/some-lib/index.cjs')).toBe(true)
  })

  it('should match PrimeNG files (excluded from optimizeDeps)', () => {
    expect(matches('node_modules/primeng/fesm2022/primeng-table.mjs')).toBe(true)
    expect(matches('node_modules/primeng/fesm2022/primeng-table.mjs?v=abc123')).toBe(true)
  })

  it('should not match non-JS files', () => {
    expect(matches('node_modules/@angular/common/fesm2022/common.d.ts')).toBe(false)
  })

  it('should not match application source files', () => {
    expect(matches('src/app/app.component.ts')).toBe(false)
  })

  it('should match libraries outside node_modules, like the Angular CLI', () => {
    expect(matches('/repo/libs/ui/dist/fesm2022/ui.mjs')).toBe(true)
    expect(matches('C:\\repo\\libs\\ui\\dist\\fesm2022\\ui.mjs?v=abc')).toBe(true)
  })
})

describe('linker: libraries outside node_modules', () => {
  const LOCAL = '/repo/libs/ui/dist/fesm2022/ui.mjs'
  const VENDOR = '/repo/node_modules/ui/fesm2022/ui.mjs'
  const transform = (options: Parameters<typeof angularLinkerPlugin>[0], id: string) =>
    (angularLinkerPlugin(options) as any).transform.handler.call({}, PIPE_CHUNK, id)

  it('maps files outside node_modules with sourcemap, node_modules ones with thirdPartySourcemaps', async () => {
    const local = await transform({ sourcemap: true }, LOCAL)
    expect(local.code).not.toContain('ngDeclare')
    expect(JSON.parse(local.map).sources).toEqual([LOCAL])
    expect((await transform({ sourcemap: true }, VENDOR)).map).toBeNull()

    const both = { sourcemap: true, thirdPartySourcemaps: true }
    expect(JSON.parse((await transform(both, LOCAL)).map).sources).toEqual([LOCAL])
    expect(JSON.parse((await transform(both, VENDOR)).map).sources).toEqual([VENDOR])
  })

  it('keeps code outside node_modules partial in a library build, not in dev', async () => {
    const run = (mode: string, id: string) =>
      (angularLinkerPlugin({ partial: true }) as any).transform.handler.call(
        { environment: { mode, config: {} } },
        PIPE_CHUNK,
        id,
      )
    expect(await run('build', LOCAL)).toBeUndefined()
    expect((await run('build', VENDOR)).code).not.toContain('ngDeclare')
    expect((await run('dev', LOCAL)).code).not.toContain('ngDeclare')
  })

  it('leaves app JavaScript without partial declarations alone', async () => {
    const code = 'export const answer = 42;\n'
    const result = await (angularLinkerPlugin() as any).transform.handler.call(
      {},
      code,
      '/repo/src/main.js',
    )
    expect(result).toBeUndefined()
  })

  describe('in Vite', () => {
    const roots: string[] = []
    afterAll(() => roots.forEach((root) => rmSync(root, { recursive: true, force: true })))

    /**
     * A pnpm-style workspace: `node_modules/ui` links to `libs/ui`, whose dist
     * holds PIPE_CHUNK, and an empty `@angular/core` for the dev server to resolve.
     */
    function workspaceRoot(): string {
      // realpath.native: the dev server only serves files under the real root.
      const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-linker-local-')))
      roots.push(root)
      mkdirSync(join(root, 'libs/ui/dist/fesm2022'), { recursive: true })
      writeFileSync(
        join(root, 'libs/ui/package.json'),
        JSON.stringify({
          name: 'ui',
          type: 'module',
          exports: { '.': { default: './dist/fesm2022/ui.mjs' } },
        }),
      )
      writeFileSync(join(root, 'libs/ui/dist/fesm2022/ui.mjs'), PIPE_CHUNK)
      mkdirSync(join(root, 'node_modules/@angular/core'), { recursive: true })
      writeFileSync(
        join(root, 'node_modules/@angular/core/package.json'),
        JSON.stringify({ name: '@angular/core', type: 'module', module: 'index.mjs' }),
      )
      writeFileSync(join(root, 'node_modules/@angular/core/index.mjs'), 'export {};\n')
      // 'junction': a directory link that Windows creates without admin rights.
      symlinkSync(join(root, 'libs/ui'), join(root, 'node_modules/ui'), 'junction')
      writeFileSync(join(root, 'main.js'), "export { AsyncPipe } from 'ui';\n")
      return root
    }

    it('links a workspace library that resolves outside node_modules in a build', async () => {
      const root = workspaceRoot()
      const output = (await build({
        root,
        configFile: false,
        logLevel: 'silent',
        plugins: [angular({ liveReload: false })],
        build: {
          write: false,
          minify: false,
          rolldownOptions: {
            input: join(root, 'main.js'),
            preserveEntrySignatures: 'strict',
            // Bundled, an empty @angular/core would let Rolldown drop the unused
            // `i0.ɵɵngDeclare*` calls, and the `ngDeclare` check would prove nothing.
            external: [/^@angular\//],
          },
        },
      })) as Rolldown.RolldownOutput
      const code = output.output.map((chunk) => (chunk.type === 'chunk' ? chunk.code : '')).join()
      expect(code).toContain('AsyncPipe_Factory')
      expect(code).not.toContain('ngDeclare')
    })

    it('links it in the dev server', async () => {
      const root = workspaceRoot()
      const server = await createServer({
        root,
        configFile: false,
        logLevel: 'silent',
        server: { middlewareMode: true, ws: false },
        plugins: [angular({ liveReload: false })],
        optimizeDeps: { noDiscovery: true },
      })
      try {
        const result = await server.environments.client.transformRequest(
          join(root, 'libs/ui/dist/fesm2022/ui.mjs'),
        )
        expect(result?.code).toContain('AsyncPipe_Factory')
        expect(result?.code).not.toContain('ngDeclare')
      } finally {
        await server.close()
      }
    })
  })
})

/**
 * Angular's own FESM bundles reach core through a namespace import, so every
 * forwardRef they ship is `i0.forwardRef(...)` rather than a bare call. The TS
 * linker matches on `callee.getSymbolName()`, which returns the property name
 * for a member expression, so both forms must unwrap.
 *
 * Verbatim shape from `@angular/forms/fesm2022/signals.mjs`. Leaving the wrapper
 * in place emits `forwardRef(() => X).ɵfac(t)`; `forwardRef` returns the arrow
 * function it was handed, so `.ɵfac` is undefined and the provider throws the
 * first time it is instantiated — which is every `[formField]` render.
 */
const NAMESPACED_FORWARD_REF_INJECTABLE = `
import * as i0 from '@angular/core';

class InputValidityMonitor {
  static ɵfac = i0.ɵɵngDeclareFactory({
    minVersion: "12.0.0",
    version: "22.0.7",
    ngImport: i0,
    type: InputValidityMonitor,
    deps: [],
    target: i0.ɵɵFactoryTarget.Injectable
  });
  static ɵprov = i0.ɵɵngDeclareInjectable({
    minVersion: "12.0.0",
    version: "22.0.7",
    ngImport: i0,
    type: InputValidityMonitor,
    providedIn: 'root',
    useClass: i0.forwardRef(() => AnimationInputValidityMonitor)
  });
}
class AnimationInputValidityMonitor extends InputValidityMonitor {}
export { InputValidityMonitor };
`

describe('linker: namespaced forwardRef', () => {
  it('unwraps `i0.forwardRef()` in useClass so the factory delegates to a real class', () => {
    const result = linkAngularPackageSync(
      NAMESPACED_FORWARD_REF_INJECTABLE,
      '/node_modules/@angular/forms/fesm2022/signals.mjs',
    )

    expect(result.linked).toBe(true)
    expect(result.code).toContain('AnimationInputValidityMonitor.ɵfac(__ngFactoryType__)')
    // `forwardRef(...).ɵfac` is always a TypeError — the wrapper returns the arrow function.
    expect(result.code).not.toMatch(/forwardRef\(\(\)\s*=>\s*\w+\)\.ɵfac/)
  })
})

/**
 * Angular 22.2.2 dropped `img|src` / `video|src` from the URL security context and added a
 * runtime shim to compensate. Older runtimes still need `ɵɵsanitizeUrl` on those bindings to
 * unwrap `SafeUrl`s, so the linker must follow the application's `angularVersion`.
 */
const IMG_SRC_COMPONENT = `
import * as i0 from '@angular/core';

class Preview {
  static ɵcmp = i0.ɵɵngDeclareComponent({
    minVersion: "14.0.0",
    version: "21.0.0",
    ngImport: i0,
    type: Preview,
    isStandalone: true,
    selector: "x-preview",
    template: '<img [src]="url">'
  });
}
export { Preview };
`

describe('linker: angularVersion', () => {
  const id = 'node_modules/x-preview/fesm2022/x-preview.mjs'

  it('sanitizes img src when linking for Angular before 22.2.2', () => {
    const result = linkAngularPackageSync(IMG_SRC_COMPONENT, id, {
      angularVersion: { major: 22, minor: 2, patch: 1 },
    })

    expect(result.code).toContain('ɵɵdomProperty("src",ctx.url,i0.ɵɵsanitizeUrl)')
  })

  it('assumes the latest Angular when no version is given', () => {
    expect(linkAngularPackageSync(IMG_SRC_COMPONENT, id).code).toContain(
      'ɵɵdomProperty("src",ctx.url)',
    )
  })

  it('forwards the plugin angularVersion through the Vite transform hook', async () => {
    const plugin = angularLinkerPlugin({
      angularVersion: { major: 22, minor: 2, patch: 1 },
    }) as any
    const result = await plugin.transform.handler.call({}, IMG_SRC_COMPONENT, id)

    expect(result?.code).toContain('ɵɵdomProperty("src",ctx.url,i0.ɵɵsanitizeUrl)')
  })

  it('forwards the plugin angularVersion through the dependency optimizer', async () => {
    const plugin = angularLinkerPlugin({
      angularVersion: { major: 22, minor: 2, patch: 1 },
    }) as any
    plugin.configResolved({ optimizeDeps: {} })
    const [optimizerPlugin] = plugin.config({}, { command: 'serve' }).optimizeDeps.rolldownOptions
      .plugins
    const code = await optimizerPlugin.load.handler.call(
      { fs: { readFile: async () => IMG_SRC_COMPONENT } },
      id,
    )

    expect(code).toContain('ɵɵdomProperty("src",ctx.url,i0.ɵɵsanitizeUrl)')
  })

  it('keys the dependency optimizer cache on angularVersion', () => {
    // Vite hashes optimizer plugin names, not their options, into the deps cache key.
    const optimizerPluginName = (plugin: any) =>
      plugin.config({}, { command: 'serve' }).optimizeDeps.rolldownOptions.plugins[0].name
    const nameFor = (angularVersion?: AngularVersion) =>
      optimizerPluginName(angularLinkerPlugin({ angularVersion }))

    expect(nameFor()).toBe('angular-linker')
    expect(nameFor({ major: 22, minor: 2, patch: 1 })).toBe('angular-linker@22.2.1')
    expect(nameFor({ major: 22, minor: 2, patch: 2 })).toBe('angular-linker@22.2.2')
    expect(nameFor({ major: 23, minor: 0, patch: 0, prerelease: 'next.1' })).toBe(
      'angular-linker@23.0.0-next.1',
    )
    // An empty prerelease is not a stable release for the linker, so it needs its own key.
    expect(nameFor({ major: 22, minor: 3, patch: 0, prerelease: '' })).toBe(
      'angular-linker@22.3.0-',
    )
  })

  it('forwards angular() angularVersion to the linker plugin', async () => {
    const link = async (angularVersion: AngularVersion) => {
      const plugin = angular({ angularVersion }).find(
        (candidate) => candidate.name === '@oxc-angular/vite-linker',
      ) as any
      return (await plugin.transform.handler.call({}, IMG_SRC_COMPONENT, id))?.code
    }

    expect(await link({ major: 22, minor: 2, patch: 1 })).toContain(
      'ɵɵdomProperty("src",ctx.url,i0.ɵɵsanitizeUrl)',
    )
    expect(await link({ major: 22, minor: 2, patch: 2 })).toContain('ɵɵdomProperty("src",ctx.url)')
  })
})

describe('linker: sourcemap', () => {
  // Absolute, as Vite ids are: maps for node_modules files follow `thirdPartySourcemaps`.
  const id = '/app/node_modules/@angular/common/fesm2022/_pipes-chunk.mjs'

  it('returns a source map only when requested', () => {
    expect(linkAngularPackageSync(PIPE_CHUNK, id).map ?? null).toBeNull()

    const result = linkAngularPackageSync(PIPE_CHUNK, id, { sourcemap: true })
    expect(result.linked).toBe(true)
    const map = JSON.parse(result.map!)
    expect(map.sources).toEqual([id])
    expect(map.mappings).not.toBe('')
  })

  it('forwards the plugin sourcemap option through the Vite transform hook', async () => {
    const transform = async (sourcemap?: boolean) =>
      (
        angularLinkerPlugin({ sourcemap, thirdPartySourcemaps: true }) as any
      ).transform.handler.call({}, PIPE_CHUNK, id)

    expect((await transform()).map).toBeNull()
    expect(JSON.parse((await transform(true)).map).sources).toEqual([id])
  })

  it('returns the map from the dependency optimizer load hook', async () => {
    const plugin = angularLinkerPlugin({ sourcemap: true, thirdPartySourcemaps: true }) as any
    plugin.configResolved({ optimizeDeps: {} })
    const [optimizerPlugin] = plugin.config({}, { command: 'serve' }).optimizeDeps.rolldownOptions
      .plugins
    const result = await optimizerPlugin.load.handler.call(
      { fs: { readFile: async () => PIPE_CHUNK } },
      id,
    )

    expect(result.code).toContain('definePipe')
    expect(JSON.parse(result.map).sources).toEqual([id])
  })

  it('maps prebundled node_modules files only with thirdPartySourcemaps', async () => {
    const plugin = angularLinkerPlugin({ sourcemap: true }) as any
    plugin.configResolved({ optimizeDeps: {} })
    const [optimizerPlugin] = plugin.config({}, { command: 'serve' }).optimizeDeps.rolldownOptions
      .plugins
    const result = await optimizerPlugin.load.handler.call(
      { fs: { readFile: async () => PIPE_CHUNK } },
      id,
    )

    expect(result).toEqual(expect.stringContaining('definePipe'))
  })

  it('keys the dependency optimizer cache on sourcemap', () => {
    // The load hook returns `{ code, map }` instead of a string, so prebundled deps
    // must be rebuilt when the option changes.
    const nameFor = (options: Parameters<typeof angularLinkerPlugin>[0]) =>
      (angularLinkerPlugin(options) as any).config({}, { command: 'serve' }).optimizeDeps
        .rolldownOptions.plugins[0].name

    expect(nameFor({ sourcemap: false })).toBe('angular-linker')
    expect(nameFor({ sourcemap: false, thirdPartySourcemaps: true })).toBe('angular-linker')
    expect(nameFor({ sourcemap: true })).toBe('angular-linker+map-local')
    expect(nameFor({ sourcemap: true, thirdPartySourcemaps: true })).toBe('angular-linker+map')
    expect(
      nameFor({
        angularVersion: { major: 22, minor: 2, patch: 2 },
        sourcemap: true,
        thirdPartySourcemaps: true,
      }),
    ).toBe('angular-linker@22.2.2+map')
  })

  it('follows angular() sourceMap.vendor, like Angular CLI', async () => {
    const link = async (sourceMap: PluginOptions['sourceMap'], file = id) => {
      const plugin = angular({ sourceMap }).find(
        (candidate) => candidate.name === '@oxc-angular/vite-linker',
      ) as any
      return plugin.transform.handler.call({}, PIPE_CHUNK, file)
    }

    // Code outside node_modules, such as a workspace library, follows `scripts`.
    const local = '/repo/libs/ui/dist/fesm2022/ui.mjs'
    expect(JSON.parse((await link(undefined, local)).map).sources).toEqual([local])
    expect((await link(false, local)).map).toBeNull()
    expect((await link({ scripts: false, vendor: true }, local)).map).toBeNull()

    // Vendor maps are off by default and `sourceMap: true` only covers scripts.
    expect((await link(undefined)).map).toBeNull()
    expect((await link(true)).map).toBeNull()
    expect((await link({ scripts: true })).map).toBeNull()
    expect((await link({ scripts: true, vendor: false })).map).toBeNull()
    expect((await link({ scripts: false, vendor: true })).map).toBeNull()
    expect(JSON.parse((await link({ scripts: true, vendor: true })).map).sources).toEqual([id])
    expect(JSON.parse((await link({ vendor: true })).map).sources).toEqual([id])
  })
})

/**
 * A template ngc 20.1.3 accepts and 20.1.4 rejects (`?.` in a two-way target). Angular's linker
 * throws `Errors found in the template:` for it, which fails the build.
 */
const TWO_WAY_SAFE_READ_COMPONENT = IMG_SRC_COMPONENT.replace(
  `'<img [src]="url">'`,
  `'<input [(x)]="a?.b.c">'`,
)

describe('linker: template errors', () => {
  const id = 'node_modules/x-preview/fesm2022/x-preview.mjs'
  const v20_1_4 = { major: 20, minor: 1, patch: 4 }
  const message =
    'Errors found in the template:\nUnsupported expression in a two-way binding (line 1, column 8 of the template)'
  // A Rollup plugin context whose `error` throws, as Rollup's does.
  const context = {
    fs: { readFile: async () => TWO_WAY_SAFE_READ_COMPONENT },
    error(error: string): never {
      throw new Error(error)
    },
  }

  it('reports the error and leaves the declaration as it is', () => {
    const result = linkAngularPackageSync(TWO_WAY_SAFE_READ_COMPONENT, id, {
      angularVersion: v20_1_4,
    })

    expect(result.linked).toBe(false)
    expect(result.code).toBe(TWO_WAY_SAFE_READ_COMPONENT)
    expect(result.errors.map((e) => e.message)).toEqual([message])
    expect(result.errors[0].helpMessage).toMatch(/^node_modules\/x-preview\/.*\.mjs:\d+:\d+$/)
    expect(
      linkAngularPackageSync(TWO_WAY_SAFE_READ_COMPONENT, id, {
        angularVersion: { major: 20, minor: 1, patch: 3 },
      }).errors,
    ).toEqual([])
  })

  it('fails the Vite transform hook', async () => {
    const plugin = angularLinkerPlugin({ angularVersion: v20_1_4 }) as any

    await expect(
      plugin.transform.handler.call(context, TWO_WAY_SAFE_READ_COMPONENT, id),
    ).rejects.toThrow(message)
  })

  it('fails the dependency optimizer', async () => {
    const plugin = angularLinkerPlugin({ angularVersion: v20_1_4 }) as any
    plugin.configResolved({ optimizeDeps: {} })
    const [optimizerPlugin] = plugin.config({}, { command: 'serve' }).optimizeDeps.rolldownOptions
      .plugins

    await expect(optimizerPlugin.load.handler.call(context, id)).rejects.toThrow(message)
  })
})

describe('linker: optimizeDeps.exclude (#695)', () => {
  const PLATFORM_SERVER = '/app/node_modules/@angular/platform-server/fesm2022/platform-server.mjs'
  const PRIMENG = '/app/node_modules/primeng/fesm2022/primeng-table.mjs?v=abc'

  const transform = (environment: unknown, id: string, exclude?: string[]) => {
    const plugin = angularLinkerPlugin() as any
    if (exclude) plugin.configResolved({ optimizeDeps: { exclude } })
    return plugin.transform.handler.call({ environment }, PIPE_CHUNK, id)
  }
  const env = (name: string, mode: string, exclude: string[]) => ({
    name,
    mode,
    config: { optimizeDeps: { exclude } },
  })

  it('links excluded packages in builds', async () => {
    const ssr = await transform(
      env('ssr', 'build', ['@angular/platform-server']),
      PLATFORM_SERVER,
      ['@angular/platform-server'],
    )
    expect(ssr?.code).not.toContain('ngDeclare')
    const client = await transform(env('client', 'build', ['primeng']), PRIMENG, ['primeng'])
    expect(client?.code).not.toContain('ngDeclare')
  })

  it('skips excluded packages in dev (#210)', async () => {
    expect(await transform(env('client', 'dev', ['primeng']), PRIMENG)).toBeUndefined()
  })

  it("uses the environment's own list in dev, not the top-level (client) one", async () => {
    const result = await transform(env('ssr', 'dev', []), PLATFORM_SERVER, [
      '@angular/platform-server',
    ])
    expect(result?.code).not.toContain('ngDeclare')
  })

  it('links when there is no environment (plain Rolldown)', async () => {
    const result = await transform(undefined, PLATFORM_SERVER, ['@angular/platform-server'])
    expect(result?.code).not.toContain('ngDeclare')
  })

  describe('in Vite', () => {
    const roots: string[] = []
    afterAll(() => roots.forEach((root) => rmSync(root, { recursive: true, force: true })))

    /**
     * A root with fake `@angular/platform-server` and `fakelib` packages holding
     * PIPE_CHUNK, and an empty `@angular/core`.
     */
    function tempRoot(): string {
      // realpath.native: the dev server only serves files under the real root.
      const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-linker-exclude-')))
      roots.push(root)
      const pkg = (name: string, code: string) => {
        const file = join(root, 'node_modules', name, 'fesm2022/index.mjs')
        mkdirSync(dirname(file), { recursive: true })
        writeFileSync(
          join(root, 'node_modules', name, 'package.json'),
          JSON.stringify({ name, type: 'module', module: 'fesm2022/index.mjs' }),
        )
        writeFileSync(file, code)
      }
      pkg('@angular/core', 'export {};\n')
      pkg('@angular/platform-server', PIPE_CHUNK)
      pkg('fakelib', PIPE_CHUNK)
      writeFileSync(
        join(root, 'main.js'),
        "export { AsyncPipe } from '@angular/platform-server';\n" +
          "export { AsyncPipe as FakePipe } from 'fakelib';\n",
      )
      return root
    }

    it('links the SSR bundle, though angular() excludes platform-server from client prebundling', async () => {
      const root = tempRoot()
      const output = (await build({
        root,
        configFile: false,
        logLevel: 'silent',
        plugins: [angular({ liveReload: false })],
        optimizeDeps: { exclude: ['fakelib'] },
        ssr: { noExternal: true },
        build: {
          ssr: join(root, 'main.js'),
          write: false,
        },
      })) as Rolldown.RolldownOutput
      const code = output.output.map((chunk) => (chunk.type === 'chunk' ? chunk.code : '')).join()
      // Both packages are linked, the one the user excluded too, like the Angular CLI.
      expect(code.match(/function AsyncPipe_Factory/g)).toHaveLength(2)
      expect(code).not.toContain('ngDeclare')
    })

    it('links platform-server in dev SSR and keeps excluded packages unlinked in the client', async () => {
      const root = tempRoot()
      const server = await createServer({
        root,
        configFile: false,
        logLevel: 'silent',
        server: { middlewareMode: true, ws: false },
        plugins: [angular({ liveReload: false })],
        optimizeDeps: { exclude: ['fakelib'], noDiscovery: true },
        ssr: { noExternal: true },
      })
      try {
        const ssr = await server.environments.ssr.transformRequest(
          join(root, 'node_modules/@angular/platform-server/fesm2022/index.mjs'),
        )
        expect(ssr?.code).not.toContain('ngDeclare')
        const client = await server.environments.client.transformRequest(
          join(root, 'node_modules/fakelib/fesm2022/index.mjs'),
        )
        expect(client?.code).toContain('ngDeclare')
      } finally {
        await server.close()
      }
    })
  })
})
