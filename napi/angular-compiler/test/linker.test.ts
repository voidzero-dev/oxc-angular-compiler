import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join, sep } from 'node:path'

import {
  build,
  createServer,
  normalizePath,
  type Plugin,
  type Rolldown,
  type ViteDevServer,
} from 'vite'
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
    afterAll(() =>
      roots.forEach((root) => rmSync(root, { recursive: true, force: true, maxRetries: 5 })),
    )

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

    it('links it in the dev server though optimizeDeps.exclude lists it', async () => {
      // Workspace libraries are often kept out of prebundling, for HMR: the app
      // must not need the JIT compiler for them.
      const root = workspaceRoot()
      const server = await createServer({
        root,
        configFile: false,
        logLevel: 'silent',
        server: { middlewareMode: true, ws: false },
        plugins: [angular({ liveReload: false })],
        optimizeDeps: { exclude: ['ui'], noDiscovery: true },
      })
      try {
        const result = await server.environments.client.transformRequest(
          join(root, 'libs/ui/dist/fesm2022/ui.mjs'),
        )
        expect(result?.code).toContain('AsyncPipe_Factory')
        expect(result?.code).toContain('\u0275\u0275definePipe(')
        expect(result?.code).not.toContain('ngDeclare')
      } finally {
        await server.close()
      }
    })

    it('keeps it partial in a build when linkerExclude lists it', async () => {
      const root = workspaceRoot()
      const output = (await build({
        root,
        configFile: false,
        logLevel: 'silent',
        plugins: [angular({ liveReload: false, linkerExclude: ['ui'] })],
        build: {
          write: false,
          minify: false,
          rolldownOptions: {
            input: join(root, 'main.js'),
            preserveEntrySignatures: 'strict',
            external: [/^@angular\//],
          },
        },
      })) as Rolldown.RolldownOutput
      const code = output.output.map((chunk) => (chunk.type === 'chunk' ? chunk.code : '')).join()
      expect(code).toContain('\u0275\u0275ngDeclarePipe(')
      expect(code).not.toContain('AsyncPipe_Factory')
    })
  })
})

/**
 * A library built with `angular({ compilationMode: 'partial' })` and Vite's
 * default minifier ships `false` as `!1`. Linking it must keep the meaning:
 * Angular's linker reads `!0` / `!1` as booleans (`isMinifiedBooleanLiteral`).
 */
describe('linker: minified partial library round trip', () => {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-linker-minified-')))
  afterAll(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
  writeFileSync(
    join(root, 'lib.ts'),
    `
import { Directive, Pipe } from '@angular/core';

@Pipe({ name: 'shout', standalone: false, pure: false })
export class ShoutPipe {
  transform(value: string) {
    return value.toUpperCase();
  }
}

@Directive({ selector: '[hl]', standalone: false })
export class HighlightDirective {}
`,
  )

  async function buildLibrary(minify?: false): Promise<string> {
    const output = (await build({
      root,
      configFile: false,
      logLevel: 'silent',
      plugins: [angular({ compilationMode: 'partial', liveReload: false })],
      build: {
        write: false,
        // Left out: Vite's default minifier.
        ...(minify === false ? { minify } : {}),
        rolldownOptions: {
          input: join(root, 'lib.ts'),
          preserveEntrySignatures: 'strict',
          external: [/^@angular\//],
        },
      },
    })) as Rolldown.RolldownOutput
    const chunks = output.output.filter((chunk) => chunk.type === 'chunk')
    expect(chunks).toHaveLength(1)
    return chunks[0].code
  }

  /** The object literals passed to `ɵɵdefinePipe` and `ɵɵdefineDirective`. */
  function definitions(code: string): string[] {
    return [...code.matchAll(/ɵɵdefine(?:Pipe|Directive)\(\{[^}]*\}/g)].map((m) => m[0])
  }

  it('keeps non-standalone pipes and directives non-standalone', async () => {
    const minified = await buildLibrary()
    // The minifier really wrote the flags as `!1`.
    expect(minified).toContain('isStandalone:!1')
    expect(minified).toContain('pure:!1')
    expect(minified).not.toMatch(/isStandalone:\s*false/)

    const linked = linkAngularPackageSync(minified, join(root, 'dist/lib.mjs'))
    expect(linked.errors).toEqual([])
    expect(linked.code).not.toContain('ngDeclare')
    const defs = definitions(linked.code)
    expect(defs).toHaveLength(2)
    for (const def of defs) expect(def).toContain('standalone: false')
    expect(defs.find((def) => def.includes('definePipe'))).toContain('pure: false')

    // Same definitions as linking the unminified build (minus renamed classes).
    const plain = await buildLibrary(false)
    expect(plain).toContain('isStandalone: false')
    const plainDefs = definitions(linkAngularPackageSync(plain, join(root, 'dist/lib.mjs')).code)
    const withoutType = (def: string) => def.replace(/type: \w+/, 'type: T')
    expect(defs.map(withoutType)).toEqual(plainDefs.map(withoutType))
  }, 60_000)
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
    const [optimizerPlugin] = plugin.config({}, { command: 'serve' }).optimizeDeps.rolldownOptions
      .plugins
    const code = await optimizerPlugin.transform.handler.call({}, IMG_SRC_COMPONENT, id)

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

  it('returns the map from the dependency optimizer transform hook', async () => {
    const plugin = angularLinkerPlugin({ sourcemap: true, thirdPartySourcemaps: true }) as any
    const [optimizerPlugin] = plugin.config({}, { command: 'serve' }).optimizeDeps.rolldownOptions
      .plugins
    const result = await optimizerPlugin.transform.handler.call({}, PIPE_CHUNK, id)

    expect(result.code).toContain('definePipe')
    expect(JSON.parse(result.map).sources).toEqual([id])
  })

  it('maps prebundled node_modules files only with thirdPartySourcemaps', async () => {
    const plugin = angularLinkerPlugin({ sourcemap: true }) as any
    const [optimizerPlugin] = plugin.config({}, { command: 'serve' }).optimizeDeps.rolldownOptions
      .plugins
    const result = await optimizerPlugin.transform.handler.call({}, PIPE_CHUNK, id)

    expect(result).toEqual(expect.stringContaining('definePipe'))
  })

  it('keys the dependency optimizer cache on sourcemap', () => {
    // The transform hook returns `{ code, map }` instead of a string, so prebundled deps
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

  it('links NgModules for the runtime compiler in JIT mode, like Angular CLI', async () => {
    const code = `import * as i0 from '@angular/core';
export class M {}
M.ɵmod = i0.ɵɵngDeclareNgModule({ minVersion: "14.0.0", version: "22.0.0", ngImport: i0, type: M, exports: [A] });`
    for (const [jit, exports, name] of [
      [false, 'exports: () => [A]', 'angular-linker@22.3.0'],
      [true, 'exports: [A]', 'angular-linker@22.3.0+jit'],
    ] as const) {
      const angularVersion = { major: 22, minor: 3, patch: 0 }
      const plugin = angular({ jit, angularVersion, sourceMap: false }).find(
        ({ name }) => name === '@oxc-angular/vite-linker',
      ) as any
      const { rolldownOptions } = plugin.config({}, { command: 'serve' }).optimizeDeps
      expect(rolldownOptions.plugins[0].name).toBe(name)
      expect(rolldownOptions.transform.define.ngJitMode).toBe(String(jit))
      const result = await plugin.transform.handler.call({}, code, id)
      expect(result.code).toContain(exports)
      expect(await rolldownOptions.plugins[0].transform.handler.call({}, code, id)).toContain(
        exports,
      )
    }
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
    'Errors found in the template:\nUnsupported expression in a two-way binding ' + `(${id}:12:23)`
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
    const [optimizerPlugin] = plugin.config({}, { command: 'serve' }).optimizeDeps.rolldownOptions
      .plugins

    await expect(
      optimizerPlugin.transform.handler.call(context, TWO_WAY_SAFE_READ_COMPONENT, id),
    ).rejects.toThrow(message)
  })
})

describe('linker: optimizeDeps.exclude (#695)', () => {
  const PLATFORM_SERVER = '/app/node_modules/@angular/platform-server/fesm2022/platform-server.mjs'
  const PRIMENG = '/app/node_modules/primeng/fesm2022/primeng-table.mjs?v=abc'

  // Like the Angular CLI, which links the packages of `prebundle.exclude`, too.
  it.each(['build', 'dev'])('links excluded packages (%s)', async (mode) => {
    for (const [name, id] of [
      ['@angular/platform-server', PLATFORM_SERVER],
      ['primeng', PRIMENG],
    ]) {
      const environment = { name: 'client', mode, config: { optimizeDeps: { exclude: [name] } } }
      const plugin = angularLinkerPlugin() as any
      const result = await plugin.transform.handler.call({ environment }, PIPE_CHUNK, id)
      expect(result?.code).toContain('AsyncPipe_Factory')
      expect(result?.code).not.toContain('ngDeclare')
    }
  })

  describe('in Vite', () => {
    const roots: string[] = []
    afterAll(() =>
      roots.forEach((root) => rmSync(root, { recursive: true, force: true, maxRetries: 5 })),
    )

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

    it('links platform-server in dev SSR and excluded packages in the client', async () => {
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
        expect(client?.code).toContain('AsyncPipe_Factory')
        expect(client?.code).not.toContain('ngDeclare')
      } finally {
        await server.close()
      }
    })

    it('has one @angular/common for prebundled and excluded packages', async () => {
      const root = tempRoot()
      const write = (name: string, code: string) => {
        const file = join(root, 'node_modules', name, 'index.js')
        mkdirSync(dirname(file), { recursive: true })
        writeFileSync(
          join(dirname(file), 'package.json'),
          JSON.stringify({ name, type: 'module', main: 'index.js' }),
        )
        writeFileSync(file, code)
        return file
      }
      write('@angular/common', 'export const dom = {};\n')
      write('@angular/platform-browser', "export { dom } from '@angular/common';\n")
      const excluded = write('excluded', "export { dom } from '@angular/common';\n")
      const server = await createServer({
        root,
        configFile: false,
        logLevel: 'silent',
        server: { middlewareMode: true, ws: false, watch: null },
        plugins: [angular({ liveReload: false })],
        // What the scan of an app finds that does not import `@angular/common`.
        optimizeDeps: {
          exclude: ['excluded'],
          include: ['@angular/platform-browser'],
          noDiscovery: true,
        },
      })
      try {
        const { client } = server.environments
        await client.depsOptimizer!.init()
        const code = (await client.transformRequest(excluded))!.code
        expect(code).toMatch(/\/deps\/@angular_common\.js/)
      } finally {
        await server.close()
      }
    }, 30_000)

    it('leaves @angular/common alone without an excluded package, or if it is one', async () => {
      const plugin = angular().find(({ name }) => name === '@oxc-angular/vite')!
      const include = async (exclude?: string[], optimizeDeps?: object, client?: object) =>
        (
          await (plugin.config as Function)(
            { optimizeDeps, environments: { client: { optimizeDeps: { exclude, ...client } } } },
            { command: 'serve' },
          )
        ).optimizeDeps.include
      expect(await include()).not.toContain('@angular/common')
      expect(await include(['fakelib'])).toContain('@angular/common')
      expect(await include(['fakelib', '@angular/common'])).not.toContain('@angular/common')
      // Nor if no Angular is prebundled: this one would bring a second `@angular/core`.
      const noDiscovery = { noDiscovery: true }
      expect(await include(['fakelib'], noDiscovery)).not.toContain('@angular/common')
      expect(await include(['fakelib'], {}, noDiscovery)).not.toContain('@angular/common')
      expect(await include(['fakelib'], noDiscovery, { noDiscovery: false })).toContain(
        '@angular/common',
      )
      const router = { include: ['@angular/router'] }
      expect(await include(['fakelib'], noDiscovery, router)).toContain('@angular/common')
    })
  })
})

describe('linker: linkerExclude', () => {
  // An ng-packagr dist outside node_modules: one `dist/package.json` with the
  // library's name, and every entry point's FESM in `dist/fesm2022`.
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-linker-name-')))
  afterAll(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
  const file = (path: string, content: string) => {
    mkdirSync(dirname(join(root, path)), { recursive: true })
    writeFileSync(join(root, path), content)
    return join(root, path)
  }
  file('libs/ui/package.json', JSON.stringify({ name: 'ui-src' }))
  file('libs/ui/dist/package.json', JSON.stringify({ name: '@ws/ui' }))
  // No name: the walk goes on to dist/package.json.
  file('libs/ui/dist/fesm2022/package.json', JSON.stringify({ type: 'module' }))
  const UI = file('libs/ui/dist/fesm2022/ws-ui.mjs', PIPE_CHUNK)
  const BUTTON = file('libs/ui/dist/fesm2022/ws-ui-button.mjs', PIPE_CHUNK)
  file('libs/broken/package.json', '{ not json')
  const BROKEN = file('libs/broken/index.mjs', PIPE_CHUNK)
  // No package.json: matched by its path.
  const VENDOR = file('node_modules/@ws/vendor/fesm2022/ws-vendor.mjs', PIPE_CHUNK)

  const env = (mode: string) => ({ name: 'client', mode, config: { optimizeDeps: {} } })
  // Whether the transform hook linked the file (it returns nothing when it skips
  // it), in `mode`, or without an environment (plain Rolldown).
  const linked = async (mode: string | undefined, id: string, exclude: string[]) => {
    const result = await (angularLinkerPlugin({ exclude }) as any).transform.handler.call(
      { environment: mode === undefined ? undefined : env(mode) },
      PIPE_CHUNK,
      id,
    )
    return result !== undefined && !result.code.includes('ngDeclare')
  }

  it('skips a library listed by its exact name, in dev and in builds', async () => {
    expect(await linked('dev', UI, ['@ws/ui'])).toBe(false)
    expect(await linked('build', UI, ['@ws/ui'])).toBe(false)
    expect(await linked(undefined, UI, ['@ws/ui'])).toBe(false)
    // The query is not part of the path (a `/` in it would change the directory).
    expect(await linked('dev', `${UI}?x=/a/b`, ['@ws/ui'])).toBe(false)
    expect(await linked('dev', `${UI}#x/y`, ['@ws/ui'])).toBe(false)
  })

  it('skips it for a `pkg/*` entry', async () => {
    expect(await linked('dev', UI, ['@ws/ui/*'])).toBe(false)
    expect(await linked('build', BUTTON, ['@ws/ui/*'])).toBe(false)
  })

  it("matches a secondary entry point by the library's name", async () => {
    // Like the node_modules path check: the file belongs to `@ws/ui`.
    expect(await linked('dev', BUTTON, ['@ws/ui'])).toBe(false)
    expect(await linked('dev', UI, ['@ws/ui/button'])).toBe(true)
  })

  it('skips a node_modules package by its path, in builds too', async () => {
    expect(await linked('build', VENDOR, ['@ws/vendor'])).toBe(false)
    expect(await linked('dev', VENDOR, ['@ws/vendor/*'])).toBe(false)
    expect(await linked('build', VENDOR, ['@ws/ui'])).toBe(true)
  })

  it('matches a node_modules file by its innermost package', async () => {
    // A dependency installed in the listed package's own node_modules is its own package.
    const CHILD = '/app/node_modules/parent/node_modules/child/fesm2022/child.mjs'
    expect(await linked('build', CHILD, ['parent'])).toBe(true)
    expect(await linked('build', CHILD, ['parent/*'])).toBe(true)
    expect(await linked('build', CHILD, ['child'])).toBe(false)
    expect(await linked('build', '/app/node_modules/parent/fesm2022/parent.mjs', ['parent'])).toBe(
      false,
    )
    expect(await linked('dev', '/app/node_modules/parent/index.mjs?v=1', ['parent/*'])).toBe(false)
    // A name prefix is another package.
    expect(await linked('build', '/app/node_modules/parent-extra/index.mjs', ['parent'])).toBe(true)
  })

  it('matches scoped node_modules packages by scope and name', async () => {
    const SCOPED = '/app/node_modules/@scope/name/fesm2022/scope-name.mjs'
    expect(await linked('build', SCOPED, ['@scope/name'])).toBe(false)
    expect(await linked('build', SCOPED, ['@scope/name/*'])).toBe(false)
    expect(await linked('build', SCOPED, ['@scope/other'])).toBe(true)
    expect(await linked('build', SCOPED, ['@scope/nam'])).toBe(true)
    expect(await linked('build', SCOPED, ['name'])).toBe(true)
    const NESTED = '/app/node_modules/@scope/name/node_modules/@other/child/index.mjs'
    expect(await linked('build', NESTED, ['@scope/name'])).toBe(true)
    expect(await linked('build', NESTED, ['@other/child'])).toBe(false)
  })

  it('matches pnpm store paths by the package after the last node_modules', async () => {
    const PNPM = '/app/node_modules/.pnpm/foo@1.0.0_bar@2.0.0/node_modules/foo/fesm2022/foo.mjs'
    expect(await linked('build', PNPM, ['foo'])).toBe(false)
    expect(await linked('build', PNPM, ['bar'])).toBe(true)
    const SCOPED = '/app/node_modules/.pnpm/@scope+name@1.0.0/node_modules/@scope/name/index.mjs'
    expect(await linked('build', SCOPED, ['@scope/name'])).toBe(false)
    expect(await linked('build', SCOPED, ['@scope/other'])).toBe(true)
  })

  it('matches Yarn PnP cache paths by package, not by a name prefix', async () => {
    const FOO = '/app/.yarn/cache/foo-npm-1.0.0-0123456789.zip/node_modules/foo/index.mjs'
    const FOO_EXTRA =
      '/app/.yarn/cache/foo-extra-npm-1.0.0-0123456789.zip/node_modules/foo-extra/index.mjs'
    expect(await linked('build', FOO, ['foo'])).toBe(false)
    expect(await linked('build', FOO, ['foo-extra'])).toBe(true)
    expect(await linked('build', FOO_EXTRA, ['foo-extra'])).toBe(false)
    expect(await linked('build', FOO_EXTRA, ['foo'])).toBe(true)
    const SCOPED =
      '/app/.yarn/cache/@scope-name-npm-1.0.0-0123456789.zip/node_modules/@scope/name/index.mjs'
    expect(await linked('build', SCOPED, ['@scope/name'])).toBe(false)
    expect(await linked('build', SCOPED, ['@scope/name-extra'])).toBe(true)
  })

  it('matches Windows paths', async () => {
    const CHILD = 'C:\\app\\node_modules\\parent\\node_modules\\child\\index.mjs'
    expect(await linked('build', CHILD, ['parent'])).toBe(true)
    expect(await linked('build', CHILD, ['child'])).toBe(false)
    expect(
      await linked('dev', 'C:\\app\\node_modules\\@scope\\name\\index.mjs?v=1', ['@scope/name']),
    ).toBe(false)
  })

  it('links a library whose name is not listed', async () => {
    expect(await linked('dev', UI, ['ui'])).toBe(true)
    expect(await linked('dev', UI, ['ui-src'])).toBe(true)
    expect(await linked('dev', UI, ['@ws/u'])).toBe(true)
    expect(await linked('dev', UI, ['@ws/ui-extra'])).toBe(true)
    expect(await linked('dev', BROKEN, ['@ws/ui'])).toBe(true)
    expect(await linked('build', UI, [])).toBe(true)
  })

  it('links ids that are not file paths', async () => {
    expect(await linked('dev', '\0virtual:ws-ui.mjs', ['@ws/ui'])).toBe(true)
    expect(await linked('dev', 'libs/ui/dist/fesm2022/ws-ui.mjs', ['@ws/ui'])).toBe(true)
  })

  it('reads a package.json written since the last lookup once a watched file changes', async () => {
    // `vite build --watch`: the build watches the FESM, not the package.json.
    const plugin = angularLinkerPlugin({ exclude: ['@ws/late'] }) as any
    const lib = file('libs/late/dist/fesm2022/late.mjs', PIPE_CHUNK)
    const run = () => plugin.transform.handler.call({ environment: env('build') }, PIPE_CHUNK, lib)
    expect(await run()).not.toBeUndefined()
    file('libs/late/dist/package.json', JSON.stringify({ name: '@ws/late' }))
    plugin.watchChange(lib, { event: 'update' })
    expect(await run()).toBeUndefined()
  })

  it('skips it in the dependency optimizer too', async () => {
    const load = (exclude: string[]) => {
      const plugin = angularLinkerPlugin({ exclude }) as any
      const [optimizerPlugin] = plugin.config({}, { command: 'serve' }).optimizeDeps.rolldownOptions
        .plugins
      return optimizerPlugin.transform.handler.call({}, PIPE_CHUNK, UI)
    }
    expect(await load(['@ws/ui'])).toBeUndefined()
    expect(await load(['other'])).toEqual(expect.stringContaining('definePipe'))
  })

  it('keys the dependency optimizer cache on the list', () => {
    // The transform hook returns other code for the listed packages.
    const nameFor = (options: Parameters<typeof angularLinkerPlugin>[0]) =>
      (angularLinkerPlugin(options) as any).config({}, { command: 'serve' }).optimizeDeps
        .rolldownOptions.plugins[0].name as string

    expect(nameFor({})).toBe('angular-linker')
    expect(nameFor({ exclude: [] })).toBe('angular-linker')
    const ui = nameFor({ exclude: ['@ws/ui'] })
    expect(ui).toMatch(/^angular-linker\+exclude-[0-9a-f]{8}$/)
    // Same packages, same key.
    expect(nameFor({ exclude: ['@ws/ui/*'] })).toBe(ui)
    expect(nameFor({ exclude: ['a', 'b'] })).toBe(nameFor({ exclude: ['b', 'a', 'a'] }))
    expect(nameFor({ exclude: ['@ws/ui', 'b'] })).not.toBe(ui)
    expect(nameFor({ exclude: ['@ws/other'] })).not.toBe(ui)
    expect(
      nameFor({
        angularVersion: { major: 22, minor: 2, patch: 2 },
        sourcemap: true,
        thirdPartySourcemaps: true,
        exclude: ['@ws/ui'],
      }),
    ).toBe(`angular-linker@22.2.2+map${ui.slice('angular-linker'.length)}`)
  })

  it('forwards angular() linkerExclude to the linker plugin', async () => {
    const pluginFor = (linkerExclude?: string[]) =>
      angular({ linkerExclude }).find(
        (candidate) => candidate.name === '@oxc-angular/vite-linker',
      ) as any
    const link = (linkerExclude?: string[]) =>
      pluginFor(linkerExclude).transform.handler.call({ environment: env('build') }, PIPE_CHUNK, UI)
    expect(await link(['@ws/ui'])).toBeUndefined()
    expect((await link()).code).not.toContain('ngDeclare')
    const optimizerName = (linkerExclude?: string[]) =>
      pluginFor(linkerExclude).config({}, { command: 'serve' }).optimizeDeps.rolldownOptions
        .plugins[0].name
    expect(optimizerName(['@ws/ui'])).toMatch(/\+exclude-[0-9a-f]{8}$/)
  })

  describe('in Vite', () => {
    const roots: string[] = []
    afterAll(() =>
      roots.forEach((dir) => rmSync(dir, { recursive: true, force: true, maxRetries: 5 })),
    )

    /**
     * A root with node_modules packages holding PIPE_CHUNK (the class renamed
     * for each) and an `@angular/core` whose functions the bundler keeps.
     */
    function packagesRoot(packages: Record<string, string>): string {
      // realpath.native: the dev server only serves files under the real root.
      const dir = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-linker-skip-')))
      roots.push(dir)
      const pkg = (path: string, code: string) => {
        mkdirSync(join(dir, 'node_modules', path), { recursive: true })
        writeFileSync(
          join(dir, 'node_modules', path, 'package.json'),
          JSON.stringify({ name: basename(path), type: 'module', module: 'index.mjs' }),
        )
        writeFileSync(join(dir, 'node_modules', path, 'index.mjs'), code)
      }
      // Empty functions or a missing export would let the bundler drop the
      // `ngDeclare*` calls, and the checks would prove nothing.
      pkg(
        '@angular/core',
        [
          'export const ChangeDetectorRef = globalThis.ChangeDetectorRef;',
          'export const \u0275\u0275FactoryTarget = globalThis.FactoryTarget;',
          ...[
            'ngDeclareFactory',
            'ngDeclarePipe',
            'definePipe',
            'directiveInject',
            'injectPipeChangeDetectorRef',
          ].map((name) => `export function \u0275\u0275${name}(d) { return globalThis.track(d); }`),
        ].join('\n'),
      )
      for (const [path, code] of Object.entries(packages)) pkg(path, code)
      return dir
    }

    it('keeps a package partial in a build, not the dependency in its node_modules', async () => {
      const dir = packagesRoot({
        parent: `${PIPE_CHUNK}export { ChildPipe } from 'child';\n`,
        'parent/node_modules/child': PIPE_CHUNK.replaceAll('AsyncPipe', 'ChildPipe'),
      })
      writeFileSync(join(dir, 'main.js'), "export { AsyncPipe, ChildPipe } from 'parent';\n")
      const output = (await build({
        root: dir,
        configFile: false,
        logLevel: 'silent',
        plugins: [angular({ liveReload: false, linkerExclude: ['parent'] })],
        build: {
          write: false,
          minify: false,
          rolldownOptions: {
            input: join(dir, 'main.js'),
            preserveEntrySignatures: 'strict',
            external: [/^@angular\//],
          },
        },
      })) as Rolldown.RolldownOutput
      const code = output.output.map((chunk) => (chunk.type === 'chunk' ? chunk.code : '')).join()
      expect(code).toContain('ChildPipe_Factory')
      expect(code).not.toContain('AsyncPipe_Factory')
      expect(code.match(/ngDeclarePipe\(/g)).toHaveLength(1)
    })

    /**
     * The code a dev server serves, in the client and SSR environments, for the
     * prebundled `fakelib`: the optimizer's output file, through Vite's
     * transform pipeline.
     */
    async function servePrebundled(linkerExclude?: string[], loader?: Plugin) {
      const dir = packagesRoot({ fakelib: PIPE_CHUNK })
      writeFileSync(join(dir, 'main.js'), "export { AsyncPipe } from 'fakelib';\n")
      const optimizeDeps = {
        include: ['fakelib'],
        noDiscovery: true,
        rolldownOptions: { plugins: loader ? [loader] : [] },
      }
      const server = await createServer({
        root: dir,
        configFile: false,
        logLevel: 'silent',
        server: { middlewareMode: true, ws: false },
        plugins: [angular({ liveReload: false, linkerExclude })],
        optimizeDeps,
        ssr: { noExternal: true },
        environments: { ssr: { optimizeDeps } },
      })
      try {
        const served: Record<string, { onDisk: string; code: string }> = {}
        for (const name of ['client', 'ssr'] as const) {
          const environment = server.environments[name]
          const optimizer = environment.depsOptimizer!
          // `init` returns at once when the server started it already.
          await optimizer.init()
          const deadline = Date.now() + 15_000
          while (optimizer.initState !== 'initialized') {
            if (Date.now() > deadline) throw new Error(`the ${name} optimizer did not finish`)
            await new Promise((resolve) => setTimeout(resolve, 20))
          }
          const info = optimizer.metadata.optimized['fakelib']!
          await info.processing
          const id = optimizer.getOptimizedDepId(info)
          expect(id).toMatch(/[\\/]node_modules[\\/]\.vite[\\/]deps(?:_ssr)?[\\/]fakelib\.js\?v=/)
          served[name] = {
            onDisk: readFileSync(info.file, 'utf-8'),
            code: (await environment.transformRequest(id))!.code,
          }
        }
        return served
      } finally {
        await server.close()
      }
    }

    it("keeps a listed package's prebundled code partial in the dev server", async () => {
      const { client } = await servePrebundled(['fakelib'])
      expect(client!.onDisk).toContain('ngDeclarePipe({')
      expect(client!.code).toContain('ngDeclarePipe({')
      expect(client!.code).not.toContain('AsyncPipe_Factory')
    }, 30_000)

    it('serves other prebundled packages linked', async () => {
      const { client, ssr } = await servePrebundled()
      // The client optimizer linked it: the transform hook has nothing left to do.
      expect(client!.onDisk).toContain('AsyncPipe_Factory')
      expect(client!.onDisk).not.toContain('ngDeclarePipe({')
      expect(client!.code).toContain('AsyncPipe_Factory')
      expect(client!.code).not.toContain('ngDeclarePipe({')
      // The SSR optimizer does not run the linker (the plugin sets the
      // top-level, client, `optimizeDeps`): the transform hook links its output.
      expect(ssr!.onDisk).toContain('ngDeclarePipe({')
      expect(ssr!.code).toContain('AsyncPipe_Factory')
      expect(ssr!.code).not.toContain('ngDeclarePipe({')
    }, 30_000)

    it('links a prebundled file that another optimizer plugin loaded', async () => {
      // Its load hook runs before the linker's plugin, and ends the load.
      let loaded = false
      const loader: Plugin = {
        name: 'user-loader',
        load(id) {
          if (!/[\\/]fakelib[\\/]/.test(id)) return
          loaded = true
          return readFileSync(id, 'utf-8')
        },
      }
      const { client } = await servePrebundled(undefined, loader)
      expect(loaded).toBe(true)
      expect(client!.onDisk).toContain('AsyncPipe_Factory')
      expect(client!.code).toContain('AsyncPipe_Factory')
      expect(client!.code).not.toContain('ngDeclarePipe({')
    }, 30_000)

    it('serves a prebundled dependency of a package in optimizeDeps.exclude linked', async () => {
      // Vite's advice for an excluded package's CommonJS dependency: `parent >
      // child` in `include`.
      const dir = packagesRoot({
        parent: "export { AsyncPipe } from 'child';\n",
        'parent/node_modules/child': PIPE_CHUNK,
      })
      writeFileSync(join(dir, 'main.js'), "export { AsyncPipe } from 'parent';\n")
      const server = await createServer({
        root: dir,
        configFile: false,
        logLevel: 'silent',
        server: { middlewareMode: true, ws: false },
        plugins: [angular({ liveReload: false })],
        optimizeDeps: { exclude: ['parent'], include: ['parent > child'], noDiscovery: true },
      })
      try {
        const environment = server.environments.client
        const optimizer = environment.depsOptimizer!
        await optimizer.init()
        const deadline = Date.now() + 15_000
        while (optimizer.initState !== 'initialized') {
          if (Date.now() > deadline) throw new Error('the optimizer did not finish')
          await new Promise((resolve) => setTimeout(resolve, 20))
        }
        const info = optimizer.metadata.optimized['parent > child']!
        await info.processing
        const { code } = (await environment.transformRequest(optimizer.getOptimizedDepId(info)))!
        expect(code).toContain('AsyncPipe_Factory')
        expect(code).not.toContain('ngDeclarePipe({')
      } finally {
        await server.close()
      }
    }, 30_000)
  })

  describe('in the dev server', () => {
    const roots: string[] = []
    afterAll(() =>
      roots.forEach((dir) => rmSync(dir, { recursive: true, force: true, maxRetries: 5 })),
    )

    /**
     * A workspace with a root package.json (without a name when `rootName` is
     * `null`), a Vite root `app`, and outside it a library dist holding
     * PIPE_CHUNK, with no package.json of its own yet.
     */
    function workspace(rootName: string | null = 'workspace') {
      // realpath.native: the watcher reports real paths.
      const base = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-linker-watch-')))
      roots.push(base)
      const write = (path: string, content: string) => {
        mkdirSync(dirname(join(base, path)), { recursive: true })
        writeFileSync(join(base, path), content)
        return join(base, path)
      }
      write(
        'package.json',
        JSON.stringify(rootName === null ? { private: true } : { name: rootName, private: true }),
      )
      write(
        'node_modules/@angular/core/package.json',
        JSON.stringify({ name: '@angular/core', type: 'module', module: 'index.mjs' }),
      )
      write('node_modules/@angular/core/index.mjs', 'export {};\n')
      write('app/main.js', 'export {};\n')
      return {
        base,
        root: join(base, 'app'),
        lib: write('libs/late/dist/fesm2022/late.mjs', PIPE_CHUNK),
        manifest: join(base, 'libs/late/dist/package.json'),
      }
    }

    /** A dev server for `root`, and every path passed to its watcher's `add`. */
    async function serverWatching(root: string) {
      const server = await createServer({
        root,
        configFile: false,
        logLevel: 'silent',
        server: { middlewareMode: true, ws: false },
        plugins: [angular({ liveReload: false, linkerExclude: ['@ws/late'] })],
        optimizeDeps: { noDiscovery: true },
      })
      const added: string[] = []
      const add = server.watcher.add.bind(server.watcher)
      server.watcher.add = ((paths: string | readonly string[]) => {
        added.push(...(typeof paths === 'string' ? [paths] : paths))
        return add(paths)
      }) as typeof server.watcher.add
      return { server, added: () => added.filter((path) => path.endsWith('package.json')) }
    }

    it('adds each package.json to the watcher once', async () => {
      const { root, lib } = workspace()
      const { server, added } = await serverWatching(root)
      try {
        for (let round = 0; round < 5; round++) {
          for (const environment of Object.values(server.environments)) {
            for (const mod of environment.moduleGraph.getModulesByFile(normalizePath(lib)) ?? []) {
              environment.moduleGraph.invalidateModule(mod)
            }
            await environment.transformRequest(lib)
          }
        }
        expect(added()).not.toEqual([])
        expect(added()).toEqual([...new Set(added())])
      } finally {
        await server.close()
      }
    })

    it('with no name found, also watches above a nameless package.json, up to the workspace', async () => {
      const { base, root, lib, manifest } = workspace(null)
      // As some libraries ship: no name, only the module type.
      const nameless = join(base, 'libs/late/dist/fesm2022/package.json')
      writeFileSync(nameless, JSON.stringify({ type: 'module' }))
      const { server, added } = await serverWatching(root)
      try {
        const result = await server.environments.client.transformRequest(lib)
        expect(result?.code).not.toContain('ngDeclare')
        expect(added()).toContain(nameless)
        expect(added()).toContain(manifest)
        expect(added()).toContain(join(base, 'package.json'))
        expect(added().filter((path) => !path.startsWith(base + sep))).toEqual([])
      } finally {
        await server.close()
      }
    })

    it('with no name found, watches only up to the workspace', async () => {
      const { base, root, lib, manifest } = workspace(null)
      const { server, added } = await serverWatching(root)
      try {
        const result = await server.environments.client.transformRequest(lib)
        expect(result?.code).not.toContain('ngDeclare')
        expect(added()).toContain(manifest)
        expect(added()).toContain(join(base, 'package.json'))
        expect(added().filter((path) => !path.startsWith(base + sep))).toEqual([])
      } finally {
        await server.close()
      }
    })

    /**
     * Whether `lib` is linked in an environment, and a function that writes its
     * package.json (no name: deletes it) until both environments give `linked`.
     * Written again now and then: the watch the first transform added may not
     * be set up yet.
     */
    function manifestWriter(server: ViteDevServer, lib: string, manifest: string) {
      const isLinked = async (environment: 'client' | 'ssr') => {
        const result = await server.environments[environment].transformRequest(lib)
        expect(result?.code).toContain('AsyncPipe')
        return !result!.code.includes('ngDeclare')
      }
      const writeUntil = async (name: string | undefined, linked: boolean) => {
        const deadline = Date.now() + 15_000
        for (let attempt = 0; ; attempt++) {
          if (attempt % 20 === 0) {
            if (name === undefined) rmSync(manifest, { force: true })
            else writeFileSync(manifest, JSON.stringify({ name, attempt }))
          }
          if ((await isLinked('client')) === linked && (await isLinked('ssr')) === linked) return
          if (Date.now() > deadline) {
            throw new Error(`still ${linked ? 'unlinked' : 'linked'} after writing ${name}`)
          }
          await new Promise((resolve) => setTimeout(resolve, 50))
        }
      }
      return { isLinked, writeUntil }
    }

    it('re-decides a library when only its package.json changes', async () => {
      const { root, lib, manifest } = workspace()
      const { server } = await serverWatching(root)
      const reloads: unknown[] = []
      const hot = server.environments.client.hot
      const send = hot.send.bind(hot)
      hot.send = ((payload: any) => {
        if (payload?.type === 'full-reload') reloads.push(payload)
        return send(payload)
      }) as typeof hot.send
      const { isLinked, writeUntil } = manifestWriter(server, lib, manifest)
      try {
        // The nearest name is the workspace's.
        expect(await isLinked('client')).toBe(true)
        expect(await isLinked('ssr')).toBe(true)

        // ng-packagr writes dist/package.json; the FESM is not touched.
        await writeUntil('@ws/late', false)
        expect(reloads).not.toEqual([])

        // Renamed away, then back, then deleted, then created again.
        await writeUntil('@ws/other', true)
        await writeUntil('@ws/late', false)
        await writeUntil(undefined, true)
        await writeUntil('@ws/late', false)
      } finally {
        await server.close()
      }
    }, 60_000)

    it('does not keep a transform that was running when its package.json changed', async () => {
      const { root, lib, manifest } = workspace()
      // Holds the library's transform after the linker's, until `release`.
      let reached!: () => void
      let release!: () => void
      const held = new Promise<void>((resolve) => (reached = resolve))
      const gate = new Promise<void>((resolve) => (release = resolve))
      let hold = false
      const server = await createServer({
        root,
        configFile: false,
        logLevel: 'silent',
        server: { middlewareMode: true, ws: false },
        plugins: [
          angular({ liveReload: false, linkerExclude: ['@ws/late'] }),
          {
            name: 'hold',
            async transform(_code, id) {
              // Vite ids use `/`, also on Windows.
              if (!hold || id !== normalizePath(lib)) return
              hold = false
              reached()
              await gate
            },
          },
        ],
        optimizeDeps: { noDiscovery: true },
      })
      const client = server.environments.client
      const transform = async () => (await client.transformRequest(lib))!.code
      try {
        expect(await transform()).not.toContain('ngDeclare')
        for (const mod of client.moduleGraph.getModulesByFile(normalizePath(lib)) ?? []) {
          client.moduleGraph.invalidateModule(mod)
        }
        // Linked under the workspace's name, then the package.json event
        // arrives before the transform ends.
        hold = true
        const running = transform()
        await held
        writeFileSync(manifest, JSON.stringify({ name: '@ws/late' }))
        server.watcher.emit('all', 'add', manifest)
        release()
        expect(await running).not.toContain('ngDeclare')
        expect(await transform()).toContain('ngDeclare')
      } finally {
        await server.close()
      }
    }, 60_000)
  })
})
