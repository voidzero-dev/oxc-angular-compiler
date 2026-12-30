/**
 * The source maps of Vite builds and of the dev server lead from the code of a template back to the
 * template, as a debugger resolves them, and to the same places as ngtsc's own source map.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join, resolve } from 'node:path'

import { build, createServer, normalizePath, type InlineConfig, type Rolldown } from 'vite'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

import { linkAngularPackageSync } from '../index.js'
import { angular } from '../vite-plugin/index.js'

const TEMPLATE = `<section class="é😀">
  <h2 [title]="user.name">😀 Hello {{ user.name }}!</h2>
  <button (click)="save(user.name); on = !on" [disabled]="!on">Save</button>
  @if (on) {
    <p>{{ items.length }} é {{ user.name }}</p>
  } @else {
    <b>off</b>
  }
  @for (item of items; track item) {
    <li (click)="pick('é' + item)">{{ item }}</li>
  }
</section>
`

const FILES: Record<string, string> = {
  'tsconfig.json': '{}',
  'main.ts': `import { Inline } from './inline.component'\n\nconsole.log(Inline)\n`,
  'page/page.component.ts': `import { Component } from '@angular/core'

// 'é' and 😀 are wider in UTF-8 than in a source map.
@Component({
  selector: 'app-page',
  templateUrl: './template/page.component.html',
  styleUrl: './page.component.css',
})
export class Page {
  user = { name: 'x' }
  items = [1, 2]
  on = true
  save(name: string) {}
  pick(item: string) {}
}
`,
  'page/template/page.component.html': TEMPLATE,
  'page/page.component.css': 'h2 { color: red }\n',
  'inline.component.ts': `import { Component } from '@angular/core'
import { Page } from './page/page.component'

@Component({
  selector: 'app-inline',
  imports: [Page],
  template: \`
    <app-page />
    <em (click)="pick(name, 1)">\\u{1F600} é {{ name }}</em>
    @switch (name) {
      @case ('a') { <i>{{ name.length }}</i> }
    }
  \`,
})
export class Inline {
  name = 'a'
  pick(a: string, b: number) {}
}
`,
}

let root: string

const write = (file: string, content: string) => {
  mkdirSync(dirname(join(root, file)), { recursive: true })
  writeFileSync(join(root, file), content)
}

beforeAll(() => {
  root = realpathSync.native(mkdtempSync(join(tmpdir(), 'template-source-maps-')))
  for (const [file, content] of Object.entries(FILES)) write(file, content)
  symlinkSync(resolve(import.meta.dirname, '../node_modules'), join(root, 'node_modules'), 'dir')
})

afterAll(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))

const config = (): InlineConfig => ({
  root,
  configFile: false,
  logLevel: 'silent',
  plugins: [
    angular({ tsconfig: join(root, 'tsconfig.json'), workspaceRoot: root, zoneless: true }),
  ],
  resolve: { preserveSymlinks: true },
})

/**
 * An instruction, or a call of a method of the component, in the code of a template. Not the
 * instructions around a listener's code, which come from nowhere.
 */
const CALL = /[\w$]+\.(ɵɵ(?!restoreView|resetView|nextContext|getCurrentView)\w+|save|pick)\(/g

interface Mapped {
  /** The name of the function that is called. */
  name: string
  /** The path of the source file, resolved against `directory`. */
  source: string
  line: number
  column: number
  /** What the source has there. */
  text: string
}

interface SourceMapJson {
  sources: string[]
  sourcesContent?: (string | null)[]
  mappings: string
}

const VLQ = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/'

/** The source position of each generated `line:column` with a segment, by the last such segment. */
function decode({ mappings }: SourceMapJson): Map<string, [source: number, ...position: number[]]> {
  const found = new Map<string, [number, ...number[]]>()
  const state = [0, 0, 0, 0]
  mappings.split(';').forEach((segments, line) => {
    state[0] = 0
    for (const segment of segments.split(',').filter(Boolean)) {
      let index = 0
      let value = 0
      let shift = 0
      for (const char of segment) {
        const digit = VLQ.indexOf(char)
        value += (digit & 31) << shift
        shift += 5
        if (digit & 32) continue
        if (index < 4) state[index++]! += value & 1 ? -(value >>> 1) : value >>> 1
        value = shift = 0
      }
      if (index === 4) found.set(`${line}:${state[0]}`, [state[1]!, state[2]!, state[3]!])
    }
  })
  return found
}

/** Where the calls in the code of the templates come from, in the order of the code. */
function mappedCalls(code: string, map: object | string, directory: string): Mapped[] {
  const json = (typeof map === 'string' ? JSON.parse(map) : map) as SourceMapJson
  const positions = decode(json)
  const calls: Mapped[] = []
  code.split('\n').forEach((text, generatedLine) => {
    for (const { index, 1: name } of text.matchAll(CALL)) {
      const position = positions.get(`${generatedLine}:${index}`)
      if (!position) continue
      const [source, line, column] = position as [number, number, number]
      calls.push({
        name: name!,
        source: normalizePath(resolve(directory, json.sources[source]!)),
        line: line + 1,
        column: column + 1,
        text: json.sourcesContent![source]!.split(/\r?\n/)[line]!.slice(column),
      })
    }
  })
  return calls
}

/** The calls of `name`s that come from a line of a template in `file`, as `name line:column`. */
function positionsIn(calls: Mapped[], file: string): string[] {
  const isTemplate = (text: string) => /^(?:<|\{\{|@|\(|\[|\\u|😀|off|Save|save|pick)/.test(text)
  return calls
    .filter(({ source, text }) => source === normalizePath(join(root, file)) && isTemplate(text))
    .map(({ name, line, column }) => `${name} ${line}:${column}`)
}

/** What ngtsc emits for the project. */
async function ngtscCalls(): Promise<Mapped[]> {
  const { createCompilerHost, NgtscProgram } = await import('@angular/compiler-cli')
  const ts = (await import('typescript')).default
  const options = {
    target: ts.ScriptTarget.ES2022,
    module: ts.ModuleKind.ES2022,
    moduleResolution: ts.ModuleResolutionKind.Bundler,
    skipLibCheck: true,
    sourceMap: true,
    inlineSources: true,
    types: [],
    rootDir: root,
    outDir: join(root, 'out'),
    enableI18nLegacyMessageIdFormat: false,
  }
  const host = createCompilerHost({ options })
  const output = new Map<string, string>()
  host.writeFile = (file, text) => output.set(normalizePath(file), text)
  const program = new NgtscProgram([join(root, 'main.ts')], options, host)
  expect(program.getNgStructuralDiagnostics()).toEqual([])
  program.emit()
  const out = normalizePath(join(root, 'out'))
  return ['page/page.component.js', 'inline.component.js'].flatMap((file) =>
    mappedCalls(
      output.get(`${out}/${file}`)!,
      output.get(`${out}/${file}.map`)!,
      dirname(join(out, file)),
    ),
  )
}

async function buildCalls() {
  const result = (await build({
    ...config(),
    build: {
      write: false,
      sourcemap: true,
      minify: false,
      rolldownOptions: { input: join(root, 'main.ts'), external: [/^@angular\//] },
    },
  })) as Rolldown.RolldownOutput
  const chunk = result.output.find((file) => file.type === 'chunk')!
  const calls = mappedCalls(chunk.code, chunk.map!, join(root, 'dist', dirname(chunk.fileName)))
  return { calls, chunk }
}

const PAGE = 'page/template/page.component.html'

/** What a call of `name` comes from. */
const textOf = (calls: Mapped[], name: string, file: string) =>
  calls
    .filter((call) => call.name === name && call.source === normalizePath(join(root, file)))
    .map(({ text }) => text)

describe('template source maps', () => {
  it('leads from a build to the templates, like ngtsc', { timeout: 60_000 }, async () => {
    const { calls, chunk } = await buildCalls()
    expect(textOf(calls, 'save', PAGE)).toEqual([
      'save(user.name); on = !on" [disabled]="!on">Save</button>',
    ])
    expect(textOf(calls, 'pick', PAGE)).toEqual([`pick('é' + item)">{{ item }}</li>`])
    expect(textOf(calls, 'pick', 'inline.component.ts')).toEqual([
      'pick(name, 1)">\\u{1F600} é {{ name }}</em>',
    ])
    expect(textOf(calls, 'ɵɵtextInterpolate2', PAGE)).toEqual([
      '{{ items.length }} é {{ user.name }}</p>',
    ])
    expect(textOf(calls, 'ɵɵrepeaterCreate', PAGE)).toEqual(['@for (item of items; track item) {'])

    const template = chunk.map!.sources.findIndex((source) => basename(source!).endsWith('.html'))
    expect(chunk.map!.sourcesContent![template]).toBe(TEMPLATE)

    const expected = await ngtscCalls()
    for (const file of [PAGE, 'inline.component.ts']) {
      const positions = positionsIn(expected, file)
      expect(positions.length).toBeGreaterThan(5)
      expect(positionsIn(calls, file)).toEqual(positions)
    }
  })

  it(
    'leads from the dev server to the templates, also after a change',
    { timeout: 60_000 },
    async () => {
      const server = await createServer({
        ...config(),
        server: { middlewareMode: true, ws: false, preTransformRequests: false, watch: null },
        optimizeDeps: { noDiscovery: true, include: [] },
      })
      const load = async (file: string) => {
        const { code, map } = (await server.transformRequest(`/${file}`))!
        return mappedCalls(code, map as object, dirname(join(root, file)))
      }
      const change = async (file: string, content: string) => {
        write(file, content)
        server.watcher.emit('change', normalizePath(join(root, file)))
        await new Promise((done) => setTimeout(done, 100))
      }
      try {
        const component = 'page/page.component.ts'
        const expected = await ngtscCalls()
        expect(positionsIn(await load(component), PAGE)).toEqual(positionsIn(expected, PAGE))
        expect(positionsIn(await load('inline.component.ts'), 'inline.component.ts')).toEqual(
          positionsIn(expected, 'inline.component.ts'),
        )

        await change('page/page.component.css', 'h2 { color: blue }\n')
        expect(positionsIn(await load(component), PAGE)).toEqual(positionsIn(expected, PAGE))

        await change(
          PAGE,
          `<!-- a new line -->\n\n${TEMPLATE.replace('user.name)', 'user.name, 1)')}`,
        )
        const changed = await load(component)
        expect(textOf(changed, 'save', PAGE)).toEqual([
          'save(user.name, 1); on = !on" [disabled]="!on">Save</button>',
        ])
        expect(changed.find(({ name }) => name === 'save')).toMatchObject({ line: 5, column: 20 })
      } finally {
        await server.close()
        write(PAGE, TEMPLATE)
        write('page/page.component.css', FILES['page/page.component.css']!)
      }
    },
  )

  it('leads from a linked library to the template in its declaration', () => {
    const library = `import * as i0 from '@angular/core';
class Lib {
  static ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "22.0.0", type: Lib, isStandalone: true, selector: "lib", ngImport: i0, template: "<b\\n (click)=\\"save('é', on)\\">\\u00e9 {{ on }}</b>" });
}
`
    const file = join(root, 'node_modules/lib/lib.mjs')
    const result = linkAngularPackageSync(library, file, { sourcemap: true })
    const calls = mappedCalls(result.code, result.map!, root)
    expect(textOf(calls, 'save', 'node_modules/lib/lib.mjs')).toEqual([
      expect.stringMatching(/^save\('é', on\)\\"/),
    ])
    expect(textOf(calls, 'ɵɵtextInterpolate1', 'node_modules/lib/lib.mjs')).toEqual([
      expect.stringMatching(/^\\u00e9 \{\{ on \}\}<\/b>/),
    ])
  })
})
