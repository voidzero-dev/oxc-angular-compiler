/**
 * What Vite's dev server does with the plugin when a file is edited, created or deleted: what the
 * open page and the module runner of a server are told, and what they get after that.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, unlinkSync, writeFileSync } from 'node:fs'
import { createServer as createHttpServer } from 'node:http'
import type { AddressInfo } from 'node:net'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

import {
  createServer,
  normalizePath,
  type HotPayload,
  type InlineConfig,
  type RunnableDevEnvironment,
} from 'vite'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'

// Importing `@angular/core` in a module runner alone can take seconds on a busy machine.
vi.setConfig({ testTimeout: 60_000 })

const cleanups: (() => unknown)[] = []

afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup()
})

const angularCore = fileURLToPath(import.meta.resolve('@angular/core'))

/** Starts a dev server for a new project of `files`. */
async function start(
  files: Record<string, string>,
  options: PluginOptions = {},
  config: InlineConfig = {},
) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), 'dev-server-events-')))
  cleanups.push(() => rmSync(root, { recursive: true, force: true }))
  const path = (file: string) => join(root, file)
  const write = (file: string, content: string) => {
    mkdirSync(dirname(path(file)), { recursive: true })
    writeFileSync(path(file), content)
  }
  for (const [file, content] of Object.entries(files)) write(file, content)

  let handled = () => {}
  const server = await createServer({
    root,
    configFile: false,
    logLevel: 'silent',
    optimizeDeps: { noDiscovery: true },
    ...config,
    server: {
      middlewareMode: true,
      ws: false,
      preTransformRequests: false,
      // Vite remembers what its resolvers find if it watches files. The events come from `report`.
      watch: { ignored: ['**'] },
      async hotUpdateEnvironments(server, hmr) {
        await Promise.all(Object.values(server.environments).map((environment) => hmr(environment)))
        handled()
      },
      ...config.server,
    },
    plugins: [
      {
        // Nothing to resolve packages from in the temp root.
        name: 'external-packages',
        resolveId: (source) =>
          source === '@angular/core'
            ? { id: pathToFileURL(angularCore).href, external: true }
            : null,
      },
      angular({ workspaceRoot: root, zoneless: true, emitClassMetadata: false, ...options }),
    ],
  })
  cleanups.push(() => server.close())
  const http = createHttpServer(server.middlewares).listen(0, '127.0.0.1')
  await new Promise((done) => http.once('listening', done))
  cleanups.push(() => http.close())
  const { port } = http.address() as AddressInfo

  const sent = vi.spyOn(server.environments.client.hot, 'send')
  const messages = () => sent.mock.calls.map(([message]) => message as unknown as HotPayload)
  const names = () =>
    messages().map((message) => ('event' in message ? message.event : message.type))

  /** Reports `event` of `file` like the watcher, and returns what the page is told. */
  async function report(event: 'change' | 'add' | 'unlink', file: string): Promise<string[]> {
    sent.mockClear()
    const done = new Promise<void>((resolve) => (handled = resolve))
    server.watcher.emit(event, normalizePath(path(file)))
    await done
    return names()
  }

  return {
    server,
    root,
    path,
    messages,
    names,
    report,
    edit: (file: string, content: string) => {
      write(file, content)
      return report('change', file)
    },
    create: (file: string, content: string) => {
      write(file, content)
      return report('add', file)
    },
    remove: (file: string) => {
      unlinkSync(path(file))
      return report('unlink', file)
    },
    /** The code of the module at `url` in an environment. */
    code: async (url: string, environment = 'client'): Promise<string> => {
      return (await server.environments[environment]!.transformRequest(url))!.code
    },
    /** What the page gets for an update of the component `id` (`a.ts@A`). */
    update: async (id: string): Promise<string> => {
      const query = `c=${encodeURIComponent(id)}&t=${Date.now()}`
      return (await fetch(`http://127.0.0.1:${port}/@ng/component?${query}`)).text()
    },
    runner: (server.environments.ssr as RunnableDevEnvironment).runner,
  }
}

const UPDATE = 'angular:component-update'

const component = (metadata: string, imports = '') => `import { Component } from '@angular/core';
${imports}
@Component({ selector: 'a-c', ${metadata} })
export class A {}
`

describe('a component that is also compiled for a server', () => {
  const files = {
    'a.ts': component("templateUrl: './a.html', styleUrl: './a.scss', styles: ['.i { top: 1px }']"),
    'a.html': 'text-1',
    'a.scss': '@use "./partial"; .a { left: partial.$left }',
    '_partial.scss': '$left: 1px;',
  }

  it.each([
    ['the page', ['client', 'ssr', 'edge']],
    ['a server', ['ssr', 'edge', 'client']],
  ])('is updated everywhere when %s asked for it first', async (_, environments) => {
    const { server, code, edit, update } = await start(files, {}, { environments: { edge: {} } })
    const expectCode = async (text: string) => {
      for (const environment of environments) {
        if (environment === 'ssr') {
          const { A } = await server.ssrLoadModule('/a.ts')
          expect(`${A.ɵcmp.template} ${A.ɵcmp.styles}`).toContain(text)
        } else {
          expect(await code('/a.ts', environment)).toContain(text)
        }
      }
    }
    await expectCode('text-1')
    const edits: [file: string, content: string, text: string][] = [
      ['a.html', 'text-2', 'text-2'],
      ['_partial.scss', '$left: 2px;', 'left: 2px'],
      ['a.scss', '.a { left: 3px }', 'left: 3px'],
      ['a.ts', files['a.ts'].replace('1px', '4px'), 'top: 4px'],
    ]
    for (const [file, content, text] of edits) {
      const messages = await edit(file, content)
      expect(messages, file).toContain(UPDATE)
      expect(messages, file).not.toContain('full-reload')
      expect(await update('a.ts@A')).toContain(text)
      await expectCode(text)
    }
  })

  it('is loaded again by the module runner', async () => {
    const { edit, runner, code } = await start({
      ...files,
      'a.ts': component(
        "templateUrl: './a.html', styleUrl: './a.scss', styles: ['.i { top: 1px }'], host: { id: ID }",
        "import { ID } from './id';",
      ),
      'id.ts': "export const ID = 'id-1';",
      'main.ts': `import { A } from './a';
const { template, styles, hostAttrs } = (A as any).ɵcmp;
((globalThis as any).devServerEvents ??= []).push([template, styles, hostAttrs].join());
`,
    })
    const loads: string[] = ((globalThis as any).devServerEvents = [])
    await runner.import('/main.ts')
    await code('/a.ts')
    expect(loads).toEqual([expect.stringMatching(/text-1.*left: 1px.*id-1/s)])
    const edits: [file: string, content: string, text: string][] = [
      ['a.html', 'text-2', 'text-2'],
      ['_partial.scss', '$left: 2px;', 'left: 2px'],
      ['a.scss', '.a { left: 3px }', 'left: 3px'],
      ['id.ts', "export const ID = 'id-2';", 'id-2'],
      ['a.ts', component("template: 'text-5'"), 'text-5'],
    ]
    for (const [file, content, text] of edits) {
      loads.length = 0
      await edit(file, content)
      // Once.
      await vi.waitFor(() => expect(loads, file).toEqual([expect.stringContaining(text)]), 10_000)
    }
  })

  it('reloads a page that only has it from the server', async () => {
    const { code, edit } = await start(files)
    await code('/a.ts', 'ssr')
    // One is Vite's, for an `.html` file that the page has no module for.
    expect(await edit('a.html', 'text-2')).toEqual(['full-reload', 'full-reload'])
    expect(await edit('_partial.scss', '$left: 2px;')).toEqual(['full-reload'])
  })
})

describe('an error that is fixed', () => {
  const files: Record<string, string> = {
    'a.ts': component("template: 'text-1', host: { id: ID }", "import { ID } from './id.js';"),
    'id.js': "export const ID = 'id-1';",
    'service.ts': `import { Injectable } from '@angular/core';
import { Dependency } from './dependency';
@Injectable()
export class Service { constructor(d: Dependency) {} }
`,
    'dependency.ts': 'export class Dependency {}',
    'plain.ts': `import { signal } from '@angular/core';
export class Plain { value = signal(1); }
`,
    'base.ts': `import { Directive, ElementRef } from '@angular/core';
@Directive()
export class Base { constructor(e: ElementRef) {} }
`,
    'derived.ts': `import { Directive } from '@angular/core';
import { Base } from './base';
@Directive({ selector: '[derived]' })
export class Derived extends Base {}
`,
  }

  it.each([
    ['a class ngtsc rejects', 'a.ts', 'a.ts', "'a-c'", '5 as any', 'NG1010'],
    ['a syntax error', 'a.ts', 'a.ts', 'A {}', 'A {', 'Expected `}`'],
    [
      'a class without a decorator',
      'plain.ts',
      'plain.ts',
      'value',
      'ngOnInit() {} value',
      'NG2007',
    ],
    [
      'a parameter without a token',
      'service.ts',
      'service.ts',
      'd: D',
      'd: string, e: D',
      'NG2003',
    ],
    ['a base class', 'base.ts', 'derived.ts', 'ElementRef)', 'string)', 'NG2016'],
    ['a value in a script', 'id.js', 'a.ts', 'ID', 'OTHER', "depends on 'ID'"],
  ])('reloads the page: %s', async (_, file, failing, from, to, message) => {
    const { code, edit } = await start(files, { strictInjectionParameters: true })
    for (const module of ['a.ts', 'service.ts', 'plain.ts', 'base.ts', 'derived.ts']) {
      await code(`/${module}`)
    }
    const bad = files[file]!.replace(from, to)
    expect(await edit(file, bad)).toEqual(['full-reload'])
    await expect(code(`/${failing}`)).rejects.toThrow(message)

    expect(await edit(file, files[file]!)).toEqual(['full-reload'])
    await code(`/${failing}`)
  })

  it('reloads the page for an edit that is undone at once', async () => {
    const { code, edit } = await start(files)
    await code('/a.ts')
    // The page may have asked for the file in between.
    expect(await edit('a.ts', files['a.ts']!.replace('A {}', 'A {'))).toEqual(['full-reload'])
    expect(await edit('a.ts', files['a.ts']!)).toEqual(['full-reload'])
    expect(await edit('a.ts', files['a.ts']!.replace('text-1', 'text-2'))).toEqual(['full-reload'])
    await code('/a.ts')
    expect(await edit('a.ts', files['a.ts']!.replace('text-1', 'text-3'))).toEqual([UPDATE])
  })
})

/**
 * The Angular CLI sends the page an `error` message when a build fails, and none of its updates. The
 * page shows the error on top of the app, until the next build succeeds.
 */
describe('an update that fails', () => {
  const files = {
    'a.ts': component("templateUrl: './a.html', styleUrl: './a.scss', styles: ['.i { top: 1px }']"),
    'a.html': '<p>text-1</p>',
    'a.scss': '@use "./partial"; .a { left: partial.$left }',
    '_partial.scss': '$left: 1px;',
    'b.ts': component("template: '', styleUrl: './b.scss'"),
    'b.scss': '@use "./partial"; .b { left: partial.$left }',
  }
  const options: PluginOptions = { inlineStylesExtension: 'scss' }

  it.each([
    ['a.html', '\n<b></p>', 'NG5002', { line: 2, column: 3 }, '<p>text-2</p>', 'text-2'],
    ['a.scss', '\n.a { left: $no }', 'Undefined variable', { line: 2 }, '.c {top: 0}', '.c['],
    [
      '_partial.scss',
      '\n$left: $no;',
      'Undefined variable',
      { line: 2 },
      '$left: 2px;',
      'left: 2px',
    ],
    [
      'a.ts',
      files['a.ts'].replace('1px', '$no'),
      'Undefined variable',
      undefined,
      files['a.ts'].replace('1px', '2px'),
      'top: 2px',
    ],
  ])('shows the error of %s until it is fixed', async (file, broken, message, loc, fixed, text) => {
    const { code, edit, messages, names, path, update } = await start(files, options)
    await code('/a.ts')

    expect(await edit(file, broken)).toContain(UPDATE)
    expect(await update('a.ts@A')).toBe('')
    expect(names()).not.toContain('angular:invalidate')
    expect(names()).not.toContain('full-reload')
    const error = messages().at(-1)
    expect(error).toMatchObject({
      type: 'error',
      err: { message: expect.stringContaining(message), plugin: '@oxc-angular/vite', stack: '' },
    })
    if (loc) {
      expect(error).toMatchObject({ err: { loc: { ...loc, file: normalizePath(path(file)) } } })
    }

    expect(await edit(file, fixed)).toContain(UPDATE)
    expect(await update('a.ts@A')).toContain(text)
    // What the Angular CLI sends to remove it.
    expect(messages().at(-1)).toEqual({ type: 'update', updates: [] })

    // Only once.
    await edit(file, fixed)
    await update('a.ts@A')
    expect(messages()).not.toContainEqual({ type: 'update', updates: [] })
  })

  it('shows one error for all components of a stylesheet, and then what is left', async () => {
    const { code, edit, messages, names, update } = await start(files, options)
    await code('/a.ts')
    await code('/b.ts')
    const errors = () => messages().filter((message) => message.type === 'error')

    await edit('_partial.scss', '$left: $no;')
    expect(await update('a.ts@A')).toBe('')
    expect(await update('b.ts@A')).toBe('')
    expect(errors()).toHaveLength(1)

    // The other component still has it.
    await edit('a.scss', '.a { top: 0 }')
    expect(await update('a.ts@A')).toContain('top: 0')
    expect(errors()).toHaveLength(1)

    await edit('_partial.scss', '$left: 2px;')
    expect(await update('b.ts@A')).toContain('left: 2px')
    expect(names().at(-1)).toBe('update')
  })

  it.each([
    ['a template', 'a.ts', files['a.ts'].replace('a.html', 'new.html'), 'new.html', 'text-2'],
    [
      'a stylesheet',
      'a.ts',
      files['a.ts'].replace('a.scss', 'n.scss'),
      'n.scss',
      '.text-2 {top: 0}',
    ],
    ['a partial', 'a.scss', '@use "./new";', '_new.scss', '.text-2 {top: 0}'],
  ])(
    'is made again when %s that is missing is created',
    async (_, file, content, created, text) => {
      const { code, create, edit, messages, update } = await start(files, options)
      await code('/a.ts')
      const told = await edit(file, content)
      if (!told.includes(UPDATE)) {
        // The edit of the metadata reloads the page, which shows the error then.
        expect(told).toContain('full-reload')
        await expect(code('/a.ts')).rejects.toThrow('Could not find')
        expect(await create(created, text)).toContain('full-reload')
        expect(await code('/a.ts')).toContain('text-2')
        return
      }
      expect(await update('a.ts@A')).toBe('')
      expect(messages().at(-1)).toMatchObject({ type: 'error' })
      expect(await create(created, text)).toContain(UPDATE)
      expect(await update('a.ts@A')).toContain('text-2')
      expect(messages().at(-1)).toEqual({ type: 'update', updates: [] })
    },
  )

  it('is not one that a page asks for twice', async () => {
    const { code, edit, names, update } = await start(files, options)
    await code('/a.ts')
    await edit('a.html', '<b></p>')
    // Two tabs.
    expect(await Promise.all([update('a.ts@A'), update('a.ts@A')])).toEqual(['', ''])
    expect(names().filter((name) => name === 'error')).toHaveLength(1)
  })
})

describe('a file that is created or deleted', () => {
  it('is read again by the components compiled from it', async () => {
    const { code, create, remove, update } = await start({
      'a.ts': component(
        "templateUrl: './a.html', styleUrl: './a.scss', host: { id: ID }",
        "import { ID } from './id';",
      ),
      'a.html': 'text-1',
      'a.scss': '@use "./partial"; .a { left: partial.$left }',
      '_partial.scss': '$left: 1px;',
      'id.ts': "export const ID = 'id-1';",
    })
    expect(await code('/a.ts')).toContain('id-1')

    expect(await remove('id.ts')).toEqual(['full-reload'])
    await expect(code('/a.ts')).rejects.toThrow("depends on 'ID'")
    expect(await create('id.ts', "export const ID = 'id-2';")).toEqual(['full-reload'])
    expect(await code('/a.ts')).toContain('id-2')

    // Deleted and written again, as by `git checkout`.
    for (const [file, content, text] of [
      ['a.html', 'text-2', 'text-2'],
      ['a.scss', '@use "./partial"; .b { left: partial.$left }', '.b[_ngcontent-%COMP%]'],
      ['_partial.scss', '$left: 2px;', 'left: 2px'],
    ] as const) {
      expect(await remove(file)).toContain(UPDATE)
      const messages = await create(file, content)
      expect(messages).toContain(UPDATE)
      expect(messages).not.toContain('full-reload')
      expect(await update('a.ts@A')).toContain(text)
      expect(await code('/a.ts')).toContain(text)
    }
  })

  it.each([
    ['a template', "templateUrl: './b.html'", 'b.html', 'text-1'],
    ['a stylesheet', "template: '', styleUrl: './b.scss'", 'b.scss', '.text-1 { top: 0 }'],
    ['a partial', "template: '', styleUrl: './a.scss'", '_b.scss', '.text-1 { top: 0 }'],
    ['an import', "template: '', styleUrl: './a.css'", 'b.css', '.text-1 { top: 0 }'],
  ])('reloads a page with an error for %s that was missing', async (_, metadata, file, content) => {
    const { code, create } = await start({
      'a.ts': component(metadata),
      'a.scss': '@use "./b";',
      'a.css': '@import "./b.css";',
    })
    await expect(code('/a.ts')).rejects.toThrow(/Could not find|Can't find|ENOENT/)
    // Vite reloads for a new `.html` file as well.
    expect(new Set(await create(file, content))).toEqual(new Set(['full-reload']))
    expect(await code('/a.ts')).toContain('text-1')
  })

  it('does nothing for one that no component uses', async () => {
    const { code, create, remove } = await start({ 'a.ts': component("template: ''") })
    await code('/a.ts')
    expect(await create('b.ts', '')).toEqual([])
    expect(await create('b.scss', '')).toEqual([])
    expect(await remove('b.ts')).toEqual([])
  })
})

describe('a file that is emptied before it is written', () => {
  const files = {
    'a.ts': component("templateUrl: './a.html', styleUrl: './a.scss', styles: ['.i { top: 1px }']"),
    'a.html': 'text-1',
    'a.scss': '@use "./partial"; .a { left: partial.$left }',
    '_partial.scss': '$left: 1px;',
  }

  it.each([
    ['a.html', 'text-2', 'text-2'],
    ['a.scss', '.b { top: 0 }', '.b[_ngcontent-%COMP%]'],
    ['_partial.scss', '$left: 2px;', 'left: 2px'],
    ['a.ts', files['a.ts'].replace('1px', '2px'), 'top: 2px'],
  ])('is read when it has its contents: %s', async (file, content, text) => {
    const { code, path, report, update } = await start(files)
    await code('/a.ts')
    writeFileSync(path(file), '')
    // The watcher drops the event of the second write.
    setTimeout(() => writeFileSync(path(file), content), 60)
    const messages = await report('change', file)
    expect(messages).toContain(UPDATE)
    expect(messages).not.toContain('full-reload')
    expect(await update('a.ts@A')).toContain(text)
    expect(await code('/a.ts')).toContain(text)
  })
})

describe('a file that is saved while a component is compiled', () => {
  it('is in what the component gives after that', async () => {
    let started = () => {}
    let wait: Promise<void> | undefined
    const { code, edit } = await start(
      {
        'a.ts': component("template: '', styleUrl: './a.scss'"),
        'a.scss': '@use "./partial"; .a { left: partial.$left }',
        '_partial.scss': '$left: 1px;',
      },
      // The update of an open page would compile the styles before the test does.
      { liveReload: false },
      {
        css: {
          postcss: {
            plugins: [
              {
                postcssPlugin: 'wait',
                async Once() {
                  started()
                  await wait
                },
              },
            ],
          },
        },
      },
    )
    await code('/a.ts')
    await edit('_partial.scss', '$left: 2px;')

    // The partial is read, but the stylesheet not compiled yet.
    let end = () => {}
    wait = new Promise((resolve) => (end = resolve))
    const isStarted = new Promise<void>((resolve) => (started = resolve))
    const first = code('/a.ts')
    await isStarted
    const edited = edit('_partial.scss', '$left: 3px;')
    await new Promise((resolve) => setTimeout(resolve, 50))
    end()
    await first
    await edited
    expect(await code('/a.ts')).toContain('left: 3px')
  })
})

// The module of a component accepts each update, and Vite ends there.
describe('a file that a component imports', () => {
  it.each([
    ['data.json', './data.json', '{ "a": "text-1" }'],
    ['util.js', './util.js', "export const a = 'text-1';"],
    ['util.mjs', './util.mjs', "export const a = 'text-1';"],
    ['note.txt', './note.txt?raw', 'text-1'],
    ['part.html', './part.html?raw', '<p>text-1</p>'],
    ['theme.css', './theme.css?inline', '.text-1 { top: 0 }'],
    ['picture.svg', './picture.svg?raw', '<svg id="text-1"/>'],
  ])('reloads the page when it changes: %s', async (file, url, content) => {
    const { code, edit, remove, create } = await start({
      'main.ts': "import './a';",
      'a.ts': component("templateUrl: './a.html'", "import { value } from './value';\nvalue();"),
      'a.html': 'template-1',
      // Not only an import of the component's own file.
      'value.ts': `import * as all from '${url}';\nexport const value = () => all;`,
      [file]: content,
    })
    const path = url.slice(1)
    const load = async () => {
      for (const module of ['/main.ts', '/a.ts', '/value.ts']) await code(module)
      return code(path)
    }
    expect(await load()).toContain('text-1')
    // Vite reloads for an `.html` file as well.
    const reloaded = (messages: string[]) =>
      expect(new Set(messages), file).toEqual(new Set(['full-reload']))

    reloaded(await edit(file, content.replace('text-1', 'text-2')))
    expect(await load()).toContain('text-2')
    // As a library build does that empties its directory first.
    expect(await remove(file)).toContain('full-reload')
    expect(await create(file, content.replace('text-1', 'text-3'))).toContain('full-reload')
    expect(await load()).toContain('text-3')

    // The template keeps its own update.
    expect(await edit('a.html', 'template-2')).not.toContain('full-reload')
  })

  it('is left to Vite if another module takes the update', async () => {
    const { code, edit } = await start({
      'main.ts': "import './a'; import './chart';",
      'a.ts': component("template: ''", "import './chart';\nimport './global.css';"),
      'chart.ts': `import data from './data.json';
export let chart = data;
import.meta.hot?.accept('./data.json', (update) => (chart = update!.default));`,
      'data.json': '{ "a": "text-1" }',
      'global.css': '.g { top: 0 }',
    })
    for (const module of ['/main.ts', '/a.ts', '/chart.ts', '/data.json', '/global.css']) {
      await code(module)
    }
    expect(await edit('data.json', '{ "a": "text-2" }')).toEqual(['update'])
    expect(await edit('global.css', '.g { top: 1px }')).toEqual(['update'])
  })
})

describe('with `liveReload: false`', () => {
  const files = {
    'a.ts': component(
      "templateUrl: './a.html', styleUrl: './a.scss', styles: ['.i { top: 1px }'], host: { id: ID }",
      "import { ID } from './id';",
    ),
    'a.html': 'text-1',
    'a.scss': '@use "./partial"; .a { left: partial.$left }',
    '_partial.scss': '$left: 1px;',
    'id.ts': "export const ID = 'id-1';",
    'data.json': '{ "data": 1 }',
    'global.css': '.g { top: 0 }',
    'main.ts': `import './global.css';
import { data } from './data.json';
import { A } from './a';
((globalThis as any).devServerEvents ??= []).push(String((A as any).ɵcmp.template) + data);
`,
  }

  it('leaves the page alone, which gets the new code when it is loaded', async () => {
    const { code, edit, create, remove, runner } = await start(files, { liveReload: false })
    const loads: string[] = ((globalThis as any).devServerEvents = [])
    await runner.import('/main.ts')
    for (const url of ['/main.ts', '/a.ts', '/id.ts', '/data.json', '/global.css']) await code(url)

    const edits: [file: string, content: string, text: string][] = [
      ['a.html', 'text-2', 'text-2'],
      ['a.scss', '@use "./partial"; .b { left: partial.$left }', '.b[_ngcontent-%COMP%]'],
      ['_partial.scss', '$left: 2px;', 'left: 2px'],
      ['id.ts', "export const ID = 'id-2';", 'id-2'],
      ['a.ts', files['a.ts'].replace('1px', '3px'), 'top: 3px'],
    ]
    for (const [file, content, text] of edits) {
      loads.length = 0
      // The template accepts the update, and the page does not have it.
      expect(await edit(file, content), file).toEqual(file === 'a.html' ? ['update'] : [])
      expect(await code('/a.ts'), file).toContain(text)
      // A server is no page.
      await vi.waitFor(() => expect(loads, file).toHaveLength(1), 10_000)
    }
    expect(await edit('data.json', '{ "data": 2 }')).toEqual([])
    expect(await edit('main.ts', files['main.ts'])).toEqual([])
    expect(await remove('id.ts')).toEqual([])
    expect(await create('id.ts', "export const ID = 'id-3';")).toEqual([])
    expect(await code('/a.ts')).toContain('id-3')
    expect(await remove('a.html')).toEqual(['update'])
    // Vite's own update of a stylesheet of the page.
    expect(await edit('global.css', '.g { top: 1px }')).toEqual(['update'])
  })
})
