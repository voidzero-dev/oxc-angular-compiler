/**
 * Library builds with plain Rolldown, as tsdown runs it: no Vite, so none of its hooks
 * (`config`, `configResolved`) and none of its plugins.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { rolldown, type InputOptions, type OutputOptions } from 'rolldown'
import { dts } from 'rolldown-plugin-dts'
import { afterEach, describe, expect, it } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'

const roots: string[] = []

afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true })
})

/** The installed directory of a package this package depends on. */
function packageDir(name: string): string {
  return dirname(createRequire(import.meta.url).resolve(`${name}/package.json`))
}

/** Writes `files` into a new project, which has `@angular/core`, and returns its root. */
function createProject(files: Record<string, string>): string {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'library-build-')))
  roots.push(root)
  const project = {
    'package.json': JSON.stringify({ name: 'lib', type: 'module' }),
    'tsconfig.json': JSON.stringify({
      compilerOptions: {
        target: 'ES2022',
        module: 'preserve',
        strict: true,
        declaration: true,
        experimentalDecorators: true,
        skipLibCheck: true,
        types: [],
      },
    }),
    ...files,
  }
  for (const [file, content] of Object.entries(project)) {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), content)
  }
  mkdirSync(join(root, 'node_modules/@angular'), { recursive: true })
  symlinkSync(packageDir('@angular/core'), join(root, 'node_modules/@angular/core'), 'junction')
  return root
}

const external: InputOptions['external'] = [/^@angular\//, /^rxjs/, 'tslib']

/** Builds `src/public-api.ts` of `root`, with its declarations, and returns the text of each file. */
async function buildLibrary(
  root: string,
  options: PluginOptions = {},
  { input, output }: { input?: InputOptions; output?: OutputOptions } = {},
): Promise<Record<string, string>> {
  const bundle = await rolldown({
    input: { index: join(root, 'src/public-api.ts') },
    cwd: root,
    external,
    logLevel: 'silent',
    plugins: [
      angular({ compilationMode: 'partial', workspaceRoot: root, ...options }),
      dts({ cwd: root, tsconfig: 'tsconfig.json' }),
    ],
    ...input,
  })
  try {
    const result = await bundle.generate({ format: 'es', ...output })
    return Object.fromEntries(
      result.output.map((file) => [
        file.fileName,
        file.type === 'chunk' ? file.code : String(file.source),
      ]),
    )
  } finally {
    await bundle.close()
  }
}

/** The names that `code` exports, with `type ` in front of the ones exported as types only. */
function exportedNames(code: string): string[] {
  const listed = [...code.matchAll(/^export (type )?\{([^}]*)\}/gm)].flatMap(
    ([, type = '', names]) =>
      names!
        .split(',')
        .map((name) => name.trim())
        .filter(Boolean)
        .map((name) => type + name),
  )
  const declared = [...code.matchAll(/^export declare (?:class|const) (\w+)/gm)].map((m) => m[1]!)
  return [...listed, ...declared].sort()
}

describe('declarations of a library build', () => {
  it('leaves the generated declarations of a class with a lifecycle hook alone', async () => {
    const root = createProject({
      'src/tick.ts': `import { Component, OnInit } from '@angular/core';

@Component({ selector: 'x-tick', template: '{{ n }}' })
export class Tick implements OnInit {
  n = 0;
  ngOnInit() {
    this.n++;
  }
}
`,
      'src/public-api.ts': `export { Tick } from './tick';\n`,
    })

    const files = await buildLibrary(root)

    expect(files['index.js']).toContain('ɵɵngDeclareComponent({')
    expect(files['index.d.ts']).toContain('ngOnInit(): void;')
    expect(files['index.d.ts']).toContain('static ɵcmp: i0.ɵɵComponentDeclaration<Tick, "x-tick"')
  }, 60_000)

  it('keeps the types that a public API exports', async () => {
    const root = createProject({
      'src/size.ts': `export type Size = 'small' | 'large';
export const pick = (size: Size): Size => size;
`,
      // The generated declarations have the comment.
      'src/other.ts': `/** Set on a \`@Component\` or a \`@Directive\`. */
export interface Other {
  a: string;
}
export type Alias = Other;
export class Cls {}
export interface Late {
  b: string;
}
`,
      'src/public-api.ts': `import { Late } from './other';
export { type Size, pick } from './size';
export type { Other } from './other';
export { type Alias, Cls } from './other';
export type { Late };
`,
    })

    const files = await buildLibrary(root)

    expect(exportedNames(files['index.js']!)).toEqual(['Cls', 'pick'])
    expect(exportedNames(files['index.d.ts']!)).toEqual(
      ['Cls', 'pick', 'type Alias', 'type Late', 'type Other', 'type Size'].sort(),
    )
  }, 60_000)
})
