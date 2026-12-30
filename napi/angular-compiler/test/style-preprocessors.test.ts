/**
 * With `sass-embedded` installed, Vite compiles Sass in another process, which keeps Node.js running
 * until Vite ends it. It is installed here as a peer dependency of Vite.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { pathToFileURL } from 'node:url'

import {
  build,
  createBuilder,
  createServer,
  type InlineConfig,
  type Plugin,
  type Rolldown,
} from 'vite'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { angular } from '../vite-plugin/index.js'

const hasProcess = () => process.getActiveResourcesInfo().includes('ProcessWrap')

let root: string
// Whether a compiler ran while a module was compiled.
let ranProcess: boolean

// Made for each build: each copy of Vite changes the hooks of a plugin once.
const watchProcess = (): Plugin => ({
  name: 'watch-process',
  sharedDuringBuild: true,
  // The dev server has nothing to resolve packages from.
  resolveId: (id) => (/^@angular\/|^tslib$/.test(id) ? { id, external: true } : null),
  transform: { order: 'post', handler: () => void (ranProcess ||= hasProcess()) },
})

beforeEach(() => {
  ranProcess = false
  root = realpathSync.native(mkdtempSync(join(tmpdir(), 'style-preprocessors-')))
  const files = {
    'tsconfig.json': '{}',
    'main.ts': `import { Component } from '@angular/core';
@Component({ selector: 'a', template: '', styleUrl: './app.scss' })
export class A {}
`,
    // Compiled twice, see `rebaseImportedUrls`.
    'app.scss': '@import "./theme/theme.css"; .a { .b { color: red } }',
    'theme/theme.css': '.t { background: url(./a.png) }',
    'theme/a.png': 'small',
  }
  for (const [file, content] of Object.entries(files)) {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), content)
  }
})

afterEach(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))

function config(): InlineConfig {
  return {
    root,
    configFile: false,
    logLevel: 'silent',
    plugins: [
      angular({ tsconfig: join(root, 'tsconfig.json'), workspaceRoot: root, zoneless: true }),
      watchProcess(),
    ],
    build: {
      write: false,
      rolldownOptions: { input: join(root, 'main.ts') },
    },
  }
}

/** The functions of another copy of Vite, by their name: a workspace can have two. */
async function otherVite() {
  const vite = dirname(createRequire(import.meta.url).resolve('vite/package.json'))
  const file = join(vite, 'dist/node/chunks/node.js')
  const other = Object.values<any>(await import(`${pathToFileURL(file).href}?other`))
  const find = (name: string) => other.find((it) => typeof it === 'function' && it.name === name)
  const found = { build: find('build'), createServer: find('createServer') }
  expect(found.build).not.toBe(build)
  return found as { build: typeof build; createServer: typeof createServer }
}

async function expectNoProcess() {
  expect(ranProcess).toBe(true)
  await vi.waitFor(() => expect(hasProcess()).toBe(false), 2000)
}

describe('the Sass compiler ends', () => {
  it('with a build', async () => {
    await build(config())
    await expectNoProcess()
  })

  it.each([{}, { sharedPlugins: true }, { sharedConfigBuild: true, sharedPlugins: true }])(
    'with an app build of several environments (%j)',
    async (builder) => {
      const environment = { build: config().build }
      const app = await createBuilder({
        ...config(),
        builder,
        environments: { client: environment, ssr: environment },
      })
      for (const each of Object.values(app.environments)) await app.build(each)
      await expectNoProcess()
    },
  )

  it('with a build of another copy of Vite', async () => {
    const other = await otherVite()
    const { output } = (await other.build(config())) as Rolldown.RolldownOutput
    expect(output[0].code).toContain('color:red')
    expect(output[0].code).toContain('url("data:image/png;')
    await expectNoProcess()
  })

  it.each(['this', 'another'])('with a dev server of %s copy of Vite', async (copy) => {
    const vite = copy === 'this' ? { createServer } : await otherVite()
    const server = await vite.createServer({
      ...config(),
      server: { middlewareMode: true, ws: false },
      optimizeDeps: { noDiscovery: true, include: [] },
    })
    try {
      const { code } = (await server.transformRequest('/main.ts'))!
      expect(code).toContain('/theme/a.png')
    } finally {
      await server.close()
    }
    await expectNoProcess()
  })
})
