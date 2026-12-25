/**
 * The plugin's `tsconfig` reaches Vite's TypeScript transform (#73): with
 * `useDefineForClassFields: false` in it (or in a config it extends), class
 * fields are lowered as `tsc` lowers them, even when no `tsconfig.json` next to
 * the sources says so.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, relative } from 'node:path'

import { build, createServer, type Rolldown } from 'vite'
import { afterAll, describe, expect, it } from 'vitest'

import { angular } from '../vite-plugin/index.js'

const roots: string[] = []
afterAll(() =>
  roots.forEach((root) => rmSync(root, { recursive: true, force: true, maxRetries: 5 })),
)

const SOURCE = `
export class Base {
  get value(): number {
    return 1
  }
}
export class Child extends Base {
  declare other: string
  value!: number
  field = 2
}
`

function tempRoot(): string {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-class-fields-')))
  roots.push(root)
  writeFileSync(
    join(root, 'tsconfig.base.json'),
    JSON.stringify({ compilerOptions: { target: 'ES2022', useDefineForClassFields: false } }),
  )
  writeFileSync(
    join(root, 'tsconfig.app.json'),
    JSON.stringify({ extends: './tsconfig.base.json', files: ['main.ts'] }),
  )
  writeFileSync(join(root, 'main.ts'), SOURCE)
  return root
}

async function bundle(
  root: string,
  tsconfig?: string,
  config: { root?: string; tsconfig?: string } = {},
): Promise<string> {
  const output = (await build({
    root,
    ...config,
    configFile: false,
    logLevel: 'silent',
    plugins: [angular({ workspaceRoot: root, liveReload: false, tsconfig })],
    build: {
      write: false,
      minify: false,
      rolldownOptions: { input: join(root, 'main.ts'), preserveEntrySignatures: 'strict' },
    },
  })) as Rolldown.RolldownOutput
  return output.output.map((chunk) => (chunk.type === 'chunk' ? chunk.code : '')).join()
}

describe('tsconfig: useDefineForClassFields', () => {
  it("lowers class fields with the plugin tsconfig's useDefineForClassFields: false", async () => {
    const root = tempRoot()
    const code = await bundle(root, join(root, 'tsconfig.app.json'))

    // As tsc: the field without initializer is gone (the base getter stays
    // visible), and the initializer is an assignment in the constructor.
    expect(code).toMatch(/this\.field = 2/)
    expect(code).not.toMatch(/^\s*value;/m)
    expect(code).not.toMatch(/^\s*field = 2;/m)
  })

  it('reads a relative path from the working directory, also when Vite has another root', async () => {
    const root = tempRoot()
    mkdirSync(join(root, 'src'))
    // Relative to cwd, as the compiler and Rolldown read it; Vite alone would
    // look in its root (`src/`).
    const code = await bundle(root, relative(process.cwd(), join(root, 'tsconfig.app.json')), {
      root: join(root, 'src'),
    })

    expect(code).toMatch(/this\.field = 2/)
  })

  it("keeps the config's own Vite tsconfig", async () => {
    const root = tempRoot()
    writeFileSync(
      join(root, 'tsconfig.native.json'),
      JSON.stringify({ compilerOptions: { target: 'ES2022', useDefineForClassFields: true } }),
    )
    const code = await bundle(root, join(root, 'tsconfig.app.json'), {
      tsconfig: join(root, 'tsconfig.native.json'),
    })

    expect(code).toMatch(/^\s*field = 2;/m)
  })

  it('lowers class fields in dev too', async () => {
    const root = tempRoot()
    const server = await createServer({
      root,
      configFile: false,
      logLevel: 'silent',
      server: { middlewareMode: true, ws: false },
      plugins: [
        angular({
          workspaceRoot: root,
          liveReload: false,
          tsconfig: join(root, 'tsconfig.app.json'),
        }),
      ],
    })
    try {
      const result = await server.environments.client.transformRequest('/main.ts')
      expect(result?.code).toMatch(/this\.field = 2/)
      expect(result?.code).not.toMatch(/^\s*value;/m)
    } finally {
      await server.close()
    }
  })

  it('keeps native fields without it, where no tsconfig.json applies', async () => {
    const code = await bundle(tempRoot())

    expect(code).toMatch(/^\s*field = 2;/m)
  })
})
