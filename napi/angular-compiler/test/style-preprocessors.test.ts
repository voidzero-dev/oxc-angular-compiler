/**
 * With `sass-embedded` installed, Vite compiles Sass in another process, which keeps Node.js running
 * until Vite ends it. It is installed here as a peer dependency of Vite.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { build, createBuilder, createServer, type InlineConfig, type Plugin } from 'vite'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { angular } from '../vite-plugin/index.js'

const hasProcess = () => process.getActiveResourcesInfo().includes('ProcessWrap')

let root: string
// Whether a compiler ran while a module was compiled.
let ranProcess: boolean

const watchProcess: Plugin = {
  name: 'watch-process',
  sharedDuringBuild: true,
  // The dev server has nothing to resolve packages from.
  resolveId: (id) => (/^@angular\/|^tslib$/.test(id) ? { id, external: true } : null),
  transform: { order: 'post', handler: () => void (ranProcess ||= hasProcess()) },
}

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
      watchProcess,
    ],
    build: {
      write: false,
      rolldownOptions: { input: join(root, 'main.ts') },
    },
  }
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

  it('with a dev server', async () => {
    const server = await createServer({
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
