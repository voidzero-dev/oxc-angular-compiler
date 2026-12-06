/**
 * The plugin's `tsconfig` reaches Vite's TypeScript transform (#73): with
 * `useDefineForClassFields: false` in it (or in a config it extends), class
 * fields are lowered as `tsc` lowers them, even when no `tsconfig.json` next to
 * the sources says so.
 */
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { build, type Rolldown } from 'vite'
import { afterAll, describe, expect, it } from 'vitest'

import { angular } from '../vite-plugin/index.js'

const roots: string[] = []
afterAll(() => roots.forEach((root) => rmSync(root, { recursive: true, force: true })))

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

async function bundle(root: string, tsconfig?: string): Promise<string> {
  const output = (await build({
    root,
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

  it('keeps native fields without it, where no tsconfig.json applies', async () => {
    const code = await bundle(tempRoot())

    expect(code).toMatch(/^\s*field = 2;/m)
  })
})
