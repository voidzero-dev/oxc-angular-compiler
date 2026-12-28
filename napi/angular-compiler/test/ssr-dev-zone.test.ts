/**
 * zone.js in the dev server, which runs the app in its own process. In a file of its own, since
 * zone.js replaces the globals of the process.
 */
import { realpathSync, symlinkSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, join } from 'node:path'
import { setImmediate as nextTask } from 'node:timers/promises'
import { types } from 'node:util'

import { createServer, isRunnableDevEnvironment, type PluginOption } from 'vite'
import { expect, it, onTestFinished } from 'vitest'

import { ssrManifestPlugin } from '../vite-plugin/angular-ssr-manifest-plugin.js'
import { angular } from '../vite-plugin/index.js'
import { app, project } from './fixtures/angular-ssr.js'

// The one that @angular/core uses.
const core = createRequire(import.meta.url).resolve('@angular/core/package.json')
const zoneJs = dirname(createRequire(realpathSync(core)).resolve('zone.js/package.json'))

interface Zone {
  current: Zone
  name: string
  fork: (options: { name: string }) => Zone
  run: <T>(callback: () => T) => T
  __symbol__: (name: string) => string
}
const globals = globalThis as unknown as { Zone?: Zone; initHasZone?: boolean }

/** The environment of a server for a project that has zone.js, which its first import loads. */
async function serverWithZone(
  files: Record<string, string>,
  plugin: PluginOption = ssrManifestPlugin({}),
) {
  const root = project({
    'src/main.server.ts': app(''),
    'node_modules/@angular/platform-server/package.json':
      '{ "name": "@angular/platform-server", "type": "module", "exports": { "./init": "./init.mjs" } }',
    'node_modules/@angular/platform-server/init.mjs':
      'globalThis.initHasZone = "Zone" in globalThis',
    ...files,
  })
  symlinkSync(zoneJs, join(root, 'node_modules/zone.js'), 'junction')
  const server = await createServer({
    configFile: false,
    root,
    logLevel: 'silent',
    plugins: [plugin],
    optimizeDeps: { noDiscovery: true, include: [] },
    server: { middlewareMode: true, watch: null, ws: false },
  })
  onTestFinished(() => server.close())
  const { ssr } = server.environments
  if (!isRunnableDevEnvironment(ssr)) throw new Error('not runnable')
  return ssr
}

it('makes native promises outside of zones, for the native code of Rolldown', async () => {
  const ssr = await serverWithZone({})

  // Rolldown calls plugins at any time, also while the server still loads what comes after zone.js.
  let loaded = false
  const loading = ssr.runner.import('/src/server.ts').finally(() => (loaded = true))
  const whileLoading: boolean[] = []
  while (!loaded) {
    await nextTask()
    if (globals.Zone) whileLoading.push(types.isPromise(Promise.resolve().then()))
  }
  await loading
  expect(globals.initHasZone).toBe(true)
  expect(whileLoading).toContain(true)
  expect(whileLoading).not.toContain(false)

  const Zone = globals.Zone!
  const Native = (async () => {})().constructor as PromiseConstructor
  expect(Promise).not.toBe(Native)
  const error = new Error('fails')
  const fail = () => {
    throw error
  }
  const chained: [string, () => Promise<unknown>, PromiseSettledResult<unknown>][] = [
    ['then', () => Promise.resolve(1).then((n) => n + 1), { status: 'fulfilled', value: 2 }],
    ['then, later', () => nextTask(1).then((n) => n + 1), { status: 'fulfilled', value: 2 }],
    [
      'then of a promise',
      () => Promise.resolve(1).then(async () => 2),
      { status: 'fulfilled', value: 2 },
    ],
    [
      'then that throws',
      () => Promise.resolve(1).then(fail),
      { status: 'rejected', reason: error },
    ],
    ['catch', () => Promise.reject(error).catch(() => 3), { status: 'fulfilled', value: 3 }],
    ['finally', () => Promise.resolve(4).finally(() => 5), { status: 'fulfilled', value: 4 }],
    [
      'finally of an error',
      () => Promise.reject(error).finally(() => 5),
      { status: 'rejected', reason: error },
    ],
  ]
  const nativeThen = (Native.prototype as never)[
    Zone.__symbol__('then')
  ] as Promise<unknown>['then']
  for (const [name, make, result] of chained) {
    const promise = make()
    expect(promise, name).toBeInstanceOf(Promise)
    expect(types.isPromise(promise), name).toBe(true)
    // As Node.js reads it.
    const settled = new Promise((resolve) => {
      void nativeThen.call(
        promise,
        (value) => resolve({ status: 'fulfilled', value }),
        (reason) => resolve({ status: 'rejected', reason }),
      )
    })
    expect(await Promise.allSettled([promise]), name).toEqual([result])
    expect(await settled, name).toEqual(result)
  }

  // The app has the promises of zone.js.
  const inZone = Zone.current.fork({ name: 'app' }).run(() => {
    const promise = Promise.resolve().then(() => Zone.current.name)
    return { promise, isNative: types.isPromise(promise) }
  })
  expect(inZone.isNative).toBe(false)
  expect(await inZone.promise).toBe('app')
})

it('leaves the promises of the importers of Vite to Sass', async () => {
  const ssr = await serverWithZone(
    {
      'tsconfig.json': '{}',
      'src/app.ts': `import { Component } from '@angular/core'
        @Component({ selector: 'app-root', template: '', styleUrl: './app.scss' })
        export class App {}`,
      'src/app.scss': "@use './theme'; :host { color: theme.$accent }",
      'src/_theme.scss': '$accent: #010203;',
    },
    angular({ outputMode: 'server' }),
  )
  await ssr.runner.import('/src/server.ts')
  expect(globals.Zone).toBeDefined()
  expect((await ssr.transformRequest('/src/app.ts'))!.code).toContain('#010203')

  const native = (async () => 1)()
  class Task extends Promise<number> {}
  expect(native).toBeInstanceOf(Promise)
  expect(native).not.toBeInstanceOf(Task)
  expect(Task.resolve(native)).toBeInstanceOf(Task)
  expect(await Task.resolve(native)).toBe(1)
  expect({}).not.toBeInstanceOf(Promise)
  // For the app, it is as zone.js has it.
  const inZone = globals.Zone!.current.fork({ name: 'app' })
  expect(inZone.run(() => native instanceof Promise)).toBe(false)
  expect(inZone.run(() => Promise.resolve() instanceof Promise)).toBe(true)
})
