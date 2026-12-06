import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { build, createServer, normalizePath, type Rolldown } from 'vite'
import { afterAll, describe, expect, it } from 'vitest'

import { angular } from '../vite-plugin/index.js'

const roots: string[] = []
afterAll(() => roots.forEach((root) => rmSync(root, { recursive: true, force: true })))

/**
 * An app whose `main.ts` reads `environment.ts` (no decorator, like the CLI's
 * environment files) and `app.component.ts` (a component), each with a
 * replacement under `src/replacements` that imports a sibling of its own.
 */
function tempRoot(): string {
  // realpath.native: the dev server only serves files under the real root.
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-file-replacements-')))
  roots.push(root)
  const write = (file: string, code: string) => {
    mkdirSync(join(root, file, '..'), { recursive: true })
    writeFileSync(join(root, file), code)
  }
  write(
    'src/main.ts',
    "import { environment } from './environment'\n" +
      "import { AppComponent } from './app.component'\n" +
      'console.log(environment, AppComponent)\n',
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

describe('fileReplacements', () => {
  it('replaces every module in a build, also files without an Angular decorator', async () => {
    const root = tempRoot()
    const output = (await build({
      root,
      configFile: false,
      logLevel: 'silent',
      plugins: [angular({ workspaceRoot: root, liveReload: false, fileReplacements })],
      build: {
        write: false,
        minify: false,
        rolldownOptions: { input: join(root, 'src/main.ts'), external: [/^@angular\//] },
      },
    })) as Rolldown.RolldownOutput
    const code = output.output.map((chunk) => (chunk.type === 'chunk' ? chunk.code : '')).join()

    expect(code).toContain('PROD_ENVIRONMENT')
    expect(code).toContain('_SUFFIX')
    expect(code).not.toContain('DEV_ENVIRONMENT')
    // The replacement's own template, read relative to the replacement.
    expect(code).toContain('PROD_TEMPLATE')
    expect(code).not.toContain('DEV_TEMPLATE')
  })

  it('serves the replacement in dev', async () => {
    const root = tempRoot()
    const server = await createServer({
      root,
      configFile: false,
      logLevel: 'silent',
      server: { middlewareMode: true, ws: false },
      optimizeDeps: { noDiscovery: true },
      plugins: [angular({ workspaceRoot: root, liveReload: false, fileReplacements })],
    })
    try {
      const resolved = await server.pluginContainer.resolveId(
        './environment',
        join(root, 'src/main.ts'),
      )
      expect(resolved?.id).toBe(normalizePath(join(root, 'src/replacements/environment.prod.ts')))
    } finally {
      await server.close()
    }
  })

  it('leaves modules that are not replaced alone', async () => {
    const root = tempRoot()
    const output = (await build({
      root,
      configFile: false,
      logLevel: 'silent',
      plugins: [angular({ workspaceRoot: root, liveReload: false })],
      build: {
        write: false,
        minify: false,
        rolldownOptions: { input: join(root, 'src/main.ts'), external: [/^@angular\//] },
      },
    })) as Rolldown.RolldownOutput
    const code = output.output.map((chunk) => (chunk.type === 'chunk' ? chunk.code : '')).join()

    expect(code).toContain('DEV_ENVIRONMENT')
    expect(code).toContain('DEV_TEMPLATE')
  })
})
