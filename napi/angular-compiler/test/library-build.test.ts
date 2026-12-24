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
import { afterEach, beforeEach, describe, expect, it } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'

const roots: string[] = []

afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true })
})

/** The installed directory of a package this package depends on. */
function packageDir(name: string): string {
  return dirname(createRequire(import.meta.url).resolve(`${name}/package.json`))
}

/**
 * Writes `files` into a new project and returns its root. `core` is the version of its
 * `@angular/core`, of which there is no more than the package.json, or the installed one.
 */
function createProject(files: Record<string, string>, core?: string): string {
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
  const coreDir = join(root, 'node_modules/@angular/core')
  if (core === undefined) {
    mkdirSync(dirname(coreDir), { recursive: true })
    symlinkSync(packageDir('@angular/core'), coreDir, 'junction')
  } else if (core) {
    mkdirSync(coreDir, { recursive: true })
    writeFileSync(join(coreDir, 'package.json'), JSON.stringify({ version: core }))
  }
  return root
}

/** What the plugin warned about in the builds of a test. */
let warnings: string[] = []
beforeEach(() => {
  warnings = []
})

const external: InputOptions['external'] = [/^@angular\//, /^rxjs/, 'tslib']

/** Builds `src/public-api.ts` of `root` and returns the text of each file. */
async function buildLibrary(
  root: string,
  options: PluginOptions = {},
  {
    input,
    output,
    plugins,
  }: { input?: InputOptions; output?: OutputOptions; plugins?: InputOptions['plugins'] } = {},
): Promise<Record<string, string>> {
  const bundle = await rolldown({
    input: { index: join(root, 'src/public-api.ts') },
    cwd: root,
    external,
    onLog(level, log) {
      if (level === 'warn' && log.plugin === '@oxc-angular/vite') warnings.push(log.message)
    },
    plugins: [angular({ compilationMode: 'partial', ...options }), plugins],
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

    const files = await buildLibrary(root, {}, { plugins: dts({ cwd: root }) })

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

    const files = await buildLibrary(root, {}, { plugins: dts({ cwd: root }) })

    expect(exportedNames(files['index.js']!)).toEqual(['Cls', 'pick'])
    expect(exportedNames(files['index.d.ts']!)).toEqual(
      ['Cls', 'pick', 'type Alias', 'type Late', 'type Other', 'type Size'].sort(),
    )
  }, 60_000)
})

/** A library of one component with `metadata`. */
const library = (metadata = "template: '<p>x</p>'") => ({
  'src/public-api.ts': `import { Component } from '@angular/core';
@Component({ selector: 'x-a', ${metadata} })
export class A {
  field = 1;
}
`,
})

// `process.cwd()` is never the project here, as when tsdown builds a package of a workspace.
describe('the project outside Vite', () => {
  it('declares the version of Angular that the library is built with', async () => {
    const files = library()
    const older = await buildLibrary(createProject(files, '21.1.5'))
    expect(
      [...older['index.js']!.matchAll(/\bversion: "([^"]*)"/g)].map((match) => match[1]),
    ).toEqual(['21.1.5', '21.1.5', '21.1.5'])

    // The option of the plugin comes before the folder of the build.
    const root = createProject(files, '20.3.1')
    const other = createProject(files, '21.1.5')
    const given = await buildLibrary(other, { workspaceRoot: root })
    expect(given['index.js']).toContain('version: "20.3.1"')
    expect(warnings).toEqual([])
  }, 60_000)

  it('warns when it does not find that version', async () => {
    const root = createProject(library(), '')
    await buildLibrary(root)
    expect(warnings).toEqual([
      expect.stringContaining(`No version of @angular/core was found in ${root}`),
    ])

    warnings = []
    await buildLibrary(root, { compilationMode: 'full' })
    await buildLibrary(root, { angularVersion: { major: 21, minor: 0, patch: 0 } })
    expect(warnings).toEqual([])
  }, 60_000)

  it('checks the angularCompilerOptions', async () => {
    const root = createProject({
      ...library(),
      'tsconfig.json': JSON.stringify({ angularCompilerOptions: { strictStandalone: true } }),
      'lib/tsconfig.json': JSON.stringify({
        angularCompilerOptions: { strictTemplates: false, extendedDiagnostics: {} },
      }),
    })
    await buildLibrary(root)
    expect(warnings).toEqual([
      expect.stringContaining('tsconfig.json sets angularCompilerOptions.strictStandalone to true'),
    ])

    // Rolldown's own option. ngtsc fails, too.
    await expect(
      buildLibrary(root, {}, { input: { tsconfig: 'lib/tsconfig.json' } }),
    ).rejects.toThrow('NG4003')
  }, 60_000)

  it('strips TypeScript with the tsconfig of the plugin', async () => {
    const root = createProject({
      ...library(),
      'tsconfig.json': JSON.stringify({ compilerOptions: { target: 'ES2022' } }),
      'tsconfig.lib.json': JSON.stringify({
        compilerOptions: { target: 'ES2022', useDefineForClassFields: false },
      }),
    })
    const files = await buildLibrary(root, { tsconfig: 'tsconfig.lib.json' })
    expect(files['index.js']).toMatch(/constructor\(\) \{\s*this\.field = 1;/)

    const own = await buildLibrary(
      root,
      { tsconfig: 'tsconfig.lib.json' },
      { input: { tsconfig: 'tsconfig.json' } },
    )
    expect(own['index.js']).not.toContain('this.field = 1')
  }, 60_000)

  it('finds the files of fileReplacements and rootDirs', async () => {
    const root = createProject({
      'src/public-api.ts': `import { Component } from '@angular/core';
import { value } from './env';
@Component({ selector: 'x-a', template: '' })
export class A {
  value = value;
}
`,
      'src/env.ts': "export const value = 'dev';\n",
      'src/env.prod.ts': "export const value = 'prod';\n",
    })
    const files = await buildLibrary(root, {
      compilationMode: 'full',
      fileReplacements: [{ replace: 'src/env.ts', with: 'src/env.prod.ts' }],
      rootDirs: ['src'],
    })
    expect(files['index.js']).toContain("'prod'".replaceAll("'", '"'))
    expect(files['index.js']).toContain('filePath: "public-api.ts"')
  }, 60_000)

  it('builds components in JIT mode', async () => {
    const root = createProject({
      ...library("templateUrl: './a.html'"),
      'src/a.html': '<b>template</b>',
    })
    const files = await buildLibrary(root, { compilationMode: 'full', jit: true })
    expect(files['index.js']).toContain('"<b>template</b>"')
  }, 60_000)
})
