/**
 * The export of an interface or a type of another file that is not written with `type`. ngtsc leaves
 * it out, as nothing has it when the app runs.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { build, createServer, type InlineConfig, type Rolldown } from 'vite'
import { afterEach, describe, expect, it } from 'vitest'

import { angular } from '../vite-plugin/index.js'

const cleanups: (() => unknown)[] = []

afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup()
})

const files = {
  'tsconfig.json': JSON.stringify({
    compilerOptions: { module: 'preserve', moduleResolution: 'bundler' },
  }),
  'types.ts': `export interface Interface { a: string }
export type Type = 'a';
export enum Enum { A = 'enum' }
export const value = 'value';
interface Default { a: string }
export default Default;
`,
  // The files that Vite would keep the exports of.
  'barrel.ts': "export { Interface, Enum, value as renamed } from './types';",
  'chain.ts': "export { Interface as Again, renamed } from './barrel';",
  'imported.ts': `import { Interface, Type, value } from './types';
export { Interface, Type as Renamed, value };
`,
  'default.ts': "import { Interface } from './types';\nexport default Interface;",
  'package.ts': "export { PackageInterface, packageValue } from 'lib';",
  'main.ts': `import { Again, renamed } from './chain';
import { Enum, Interface } from './barrel';
import { Renamed, value } from './imported';
import Default from './default';
import { PackageInterface, packageValue } from './package';
const typed: [Again?, Interface?, Renamed?, Default?, PackageInterface?] = [];
console.log(typed, renamed, Enum.A, value, packageValue);
`,
  'node_modules/lib/package.json': JSON.stringify({
    name: 'lib',
    type: 'module',
    exports: { types: './index.d.ts', default: './index.js' },
  }),
  'node_modules/lib/index.d.ts':
    'export interface PackageInterface { a: string }\nexport declare const packageValue: string;',
  'node_modules/lib/index.js': "export const packageValue = 'package';",
}

function config(jit: boolean): InlineConfig & { root: string } {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'type-exports-')))
  cleanups.push(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
  for (const [file, content] of Object.entries(files)) {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), content)
  }
  return {
    root,
    configFile: false,
    logLevel: 'silent',
    plugins: [angular({ workspaceRoot: root, zoneless: true, jit })],
  }
}

describe.each([{ jit: false }, { jit: true }])('exports of types: %j', ({ jit }) => {
  it('are left out of a build', async () => {
    const inline = config(jit)
    const { output } = (await build({
      ...inline,
      build: {
        write: false,
        minify: false,
        rolldownOptions: {
          input: join(inline.root, 'main.ts'),
          external: ['@angular/compiler'],
        },
      },
    })) as Rolldown.RolldownOutput
    for (const text of ['enum', 'value', 'package']) expect(output[0].code).toContain(`"${text}"`)
  })

  it('are left out of what the dev server gives', async () => {
    const server = await createServer({
      ...config(jit),
      server: { middlewareMode: true, ws: false, watch: null },
      optimizeDeps: { noDiscovery: true, include: [] },
    })
    cleanups.push(() => server.close())
    for (const [file, kept] of [
      ['barrel.ts', ['Enum', 'renamed']],
      ['chain.ts', ['renamed']],
      ['imported.ts', ['value']],
      ['default.ts', []],
      ['package.ts', ['packageValue']],
    ] as const) {
      const { code } = (await server.environments.client.transformRequest(`/${file}`))!
      expect(code, file).not.toMatch(/Interface|Type|Again|Renamed|default/)
      for (const name of kept) expect(code, file).toContain(name)
      expect(code.includes('jit-compiler'), file).toBe(jit)
    }
  })
})
