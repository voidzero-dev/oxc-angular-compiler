/**
 * With `server.hmr: false` (always under Vitest), Vite never calls
 * `handleHotUpdate`, so a file the compiler read for another one (an inlined
 * `const enum`, a decorator-metadata value) reaches its readers through the
 * module graph: the plugin gives each reader an edge to it. Vite then drops
 * the reader's cached transform when the file changes, and Vitest finds the
 * tests to re-run through the same edge.
 */
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { createServer, normalizePath, type ServerOptions, type ViteDevServer } from 'vite'
import { afterAll, afterEach, describe, expect, it } from 'vitest'

import { angular } from '../vite-plugin/index.js'

const roots: string[] = []
const servers: ViteDevServer[] = []
afterEach(async () => {
  await Promise.all(servers.splice(0).map((server) => server.close()))
})
afterAll(() =>
  roots.forEach((root) => rmSync(root, { recursive: true, force: true, maxRetries: 5 })),
)

const COMPONENT = `
import { Component } from '@angular/core';
import { E } from './e';
@Component({ selector: 'app-enum', template: '' })
export class EnumComponent { v = E.A; }
`
const STORE = `
import { signal } from '@angular/core';
import { E } from './e';
export const s = signal(E.A);
`
// The import stays in the output: `INPUTS` is used at run time too.
const META_COMPONENT = `
import { Component } from '@angular/core';
import { INPUTS } from './meta';
@Component({ selector: 'app-meta', template: '', inputs: INPUTS })
export class MetaComponent { names = INPUTS; }
`

function tempRoot(): string {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-script-deps-')))
  roots.push(root)
  writeFileSync(join(root, 'e.ts'), 'export const enum E { A = 1 }\n')
  writeFileSync(join(root, 'meta.ts'), "export const INPUTS = ['first'];\n")
  writeFileSync(join(root, 'enum.component.ts'), COMPONENT)
  writeFileSync(join(root, 'store.ts'), STORE)
  writeFileSync(join(root, 'meta.component.ts'), META_COMPONENT)
  return root
}

async function startServer(root: string, hmr: ServerOptions['hmr']): Promise<ViteDevServer> {
  const server = await createServer({
    root,
    configFile: false,
    logLevel: 'silent',
    server: { middlewareMode: true, ws: false, preTransformRequests: false, hmr, watch: null },
    optimizeDeps: { noDiscovery: true },
    plugins: [
      {
        // Nothing to resolve `@angular/core` from in the temp root.
        name: 'external-angular',
        resolveId: (source) =>
          source.startsWith('@angular/') ? { id: source, external: true } : null,
      },
      angular({ workspaceRoot: root }),
    ],
  })
  servers.push(server)
  return server
}

/** Edit `file` the way the watcher reports it. */
function edit(server: ViteDevServer, file: string, contents: string): Promise<void> {
  writeFileSync(file, contents)
  server.watcher.emit('change', normalizePath(file))
  // The watcher's handler is async; let it finish.
  return new Promise((resolve) => setTimeout(resolve, 50))
}

describe('a file the compiler read, with server.hmr false (Vitest)', () => {
  // Vite's TypeScript transform after the plugin reformats the call, and before Vite 8.4 drops
  // the `/* E.A */` comments.
  it.each([
    ['a component', 'enum.component.ts', /v = 1\b/, /v = 2\b/],
    ['an undecorated signal file', 'store.ts', /signal\(\s*1\b/, /signal\(\s*2\b/],
  ])('re-transforms %s that inlined its const enum', async (_, reader, before, after) => {
    const root = tempRoot()
    const server = await startServer(root, false)
    expect((await server.transformRequest(`/${reader}`))?.code).toMatch(before)

    // The reader is an importer of the enum file in the module graph.
    const enumModule = await server.moduleGraph.getModuleByUrl('/e.ts')
    expect([...(enumModule?.importers ?? [])].map((mod) => mod.file)).toContain(
      normalizePath(join(root, reader)),
    )

    await edit(server, join(root, 'e.ts'), 'export const enum E { A = 2 }\n')
    const code = (await server.transformRequest(`/${reader}`))?.code
    expect(code).toMatch(after)
    expect(code).not.toMatch(before)
  })

  it('re-transforms a component whose import of the file stays in the output', async () => {
    // Vite only soft-invalidates (rewrites the import URLs of) the cached
    // transform of a module that imports the changed file in its code.
    const root = tempRoot()
    const server = await startServer(root, false)
    expect((await server.transformRequest('/meta.component.ts'))?.code).toContain('first: "first"')

    await edit(server, join(root, 'meta.ts'), "export const INPUTS = ['second'];\n")
    const code = (await server.transformRequest('/meta.component.ts'))?.code
    expect(code).toContain('second: "second"')
  })

  it('keeps the file out of the module graph with HMR on', async () => {
    const root = tempRoot()
    const server = await startServer(root, undefined)
    await server.transformRequest('/enum.component.ts')

    const enumModule = await server.moduleGraph.getModuleByUrl('/e.ts')
    expect([...(enumModule?.importers ?? [])]).toEqual([])
  })
})
