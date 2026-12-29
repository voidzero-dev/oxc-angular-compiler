/**
 * Templates and styles that the code names in another case than the disk, on a disk that ignores
 * case, as those of Windows and macOS do. Real files, watchers, servers and builds: nothing here is
 * mocked.
 */
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmdirSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'

import { build, createServer, type InlineConfig, type Rolldown } from 'vite'
import { describe, expect, it, onTestFinished, vi } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'
import { swapCase } from '../vite-plugin/utils/case-sensitive.js'

const TIMEOUT = 60_000
vi.setConfig({ testTimeout: TIMEOUT })

const ignoresCase = existsSync(swapCase(tmpdir()))

/** Whether an `é` of one character is the same as one of two, as on macOS. */
const ignoresAccentForm = (() => {
  const directory = mkdtempSync(join(tmpdir(), '\u00e9-'))
  const isIgnored = existsSync(directory.normalize('NFD'))
  rmdirSync(directory)
  return isIgnored
})()

interface Component {
  imports?: string
  /** What is in its decorator. */
  metadata: string
  /** The name on the disk of the file that is edited. */
  file: string
  /** Files that lead to it. */
  others?: Record<string, string>
}

const COMPONENTS: Record<string, Component> = {
  template: { metadata: "templateUrl: './Template.html'", file: 'src/template.html' },
  directory: { metadata: "templateUrl: './Views/page.html'", file: 'src/views/page.html' },
  outside: { metadata: "templateUrl: '../../Shared/outside.html'", file: '../shared/outside.html' },
  style: { metadata: "template: '', styleUrl: './Style.css'", file: 'src/style.css' },
  import: {
    metadata: "template: '', styleUrl: './import.css'",
    file: 'src/imported.css',
    others: { 'src/import.css': "@import './Imported.css';" },
  },
  partial: {
    metadata: "template: '', styleUrl: './use.scss'",
    file: 'src/_partial.scss',
    others: { 'src/use.scss': "@use './Partial';" },
  },
}

/** Writes a project in a new directory. The files of `late` are not there at first. */
function createProject(
  components: Record<string, Component>,
  late: Record<string, Component> = {},
) {
  const directory = realpathSync.native(mkdtempSync(join(tmpdir(), 'names-in-another-case-')))
  onTestFinished(() => rmSync(directory, { recursive: true, force: true, maxRetries: 10 }))
  const root = join(directory, 'app')
  const write = (file: string, text: string) => {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), text)
  }
  const writeText = ({ file }: Component, text: string) => {
    if (file.endsWith('.ts')) write(file, `export const WORD = '${text}'`)
    else write(file, file.endsWith('.html') ? text : `.a { content: '${text}' }`)
  }

  const writeCode = (name: string, { imports = '', metadata }: Component) =>
    write(
      `src/${name}.ts`,
      `import { Component } from '@angular/core'
${imports}
@Component({ selector: 'a-${name}', ${metadata} })
export class A {}
console.log(A)
`,
    )

  write('tsconfig.json', '{}')
  for (const [name, component] of Object.entries({ ...components, ...late })) {
    writeCode(name, component)
    for (const [file, text] of Object.entries(component.others ?? {})) write(file, text)
  }
  for (const component of Object.values(components)) writeText(component, 'old-text')

  return {
    root,
    writeCode,
    rename: (from: string, to: string) => renameSync(join(root, from), join(root, to)),
    /** Writes the files until `code` has the new text of each, as a watcher can begin late. */
    edit: (
      components: Record<string, Component>,
      text: string,
      code: (name: string) => string | Promise<string>,
    ) =>
      vi.waitFor(
        async () => {
          for (const component of Object.values(components)) writeText(component, text)
          await sleep(500)
          const old: string[] = []
          for (const name of Object.keys(components)) {
            if (!(await code(name)).includes(text)) old.push(name)
          }
          expect(old, 'without the edit').toEqual([])
        },
        { timeout: TIMEOUT / 3, interval: 100 },
      ),
  }
}

const config = (root: string, jit: boolean, options?: PluginOptions): InlineConfig => ({
  root,
  configFile: false,
  logLevel: 'silent',
  plugins: [
    {
      // Nothing to resolve packages from in the temp root.
      name: 'external-packages',
      enforce: 'pre',
      resolveId: (id) => (/^(@angular\/|tslib$)/.test(id) ? { id, external: true } : null),
    },
    angular({ jit, workspaceRoot: root, zoneless: true, ...options }),
  ],
})

/** Starts a dev server. The function has the code of a component and its resources in a page. */
async function serve(
  root: string,
  jit: boolean,
  options?: PluginOptions,
  preserveSymlinks = false,
) {
  const server = await createServer({
    ...config(root, jit, options),
    resolve: { preserveSymlinks },
    optimizeDeps: { noDiscovery: true },
    server: {
      middlewareMode: true,
      ws: false,
      preTransformRequests: false,
      fs: { strict: false },
    },
  })
  onTestFinished(() => server.close())
  const { client } = server.environments
  const load = async (url: string) => (await client.transformRequest(url))?.code ?? ''
  return async (name: string) => {
    try {
      const code = await load(`/src/${name}.ts`)
      const [, url] = /from "([^"]*(?:&raw|angular:jit)[^"]*)"/.exec(code) ?? []
      // As Vite's middleware does.
      return url ? await load(url.replace('/@id/__x00__', '\0').replace('?import&', '?')) : code
    } catch (error) {
      return (error as Error).message
    }
  }
}

/** Starts `vite build --watch`. The function has the code of a component in the last build. */
async function watchBuild(root: string, jit: boolean, names: string[]) {
  const input = Object.fromEntries(names.map((name) => [name, join(root, `src/${name}.ts`)]))
  const watcher = (await build({
    ...config(root, jit),
    build: { watch: {}, rolldownOptions: { input, output: { entryFileNames: '[name].js' } } },
  })) as Rolldown.RolldownWatcher
  onTestFinished(() => watcher.close())
  await new Promise<void>((resolve) => {
    watcher.on('event', ({ code }) => {
      if (code === 'END') resolve()
    })
  })
  return (name: string) => {
    const directory = join(root, 'dist')
    if (!existsSync(directory)) return ''
    const file = readdirSync(directory).find((file) => file === `${name}.js`)
    return file ? readFileSync(join(directory, file), 'utf8') : ''
  }
}

describe.each([
  ['AOT', false],
  ['JIT', true],
])('%s: a file that the code names in another case than the disk', (_, jit) => {
  it.runIf(ignoresCase)('is watched by the dev server', async () => {
    const { root, edit } = createProject(COMPONENTS)
    const code = await serve(root, jit)
    for (const name of Object.keys(COMPONENTS)) expect(await code(name)).toContain('old-text')
    await edit(COMPONENTS, 'new-text', code)
    await edit(COMPONENTS, 'last-text', code)
  })

  it.runIf(ignoresCase)('is watched by a build', async () => {
    const { root, edit } = createProject(COMPONENTS)
    const code = await watchBuild(root, jit, Object.keys(COMPONENTS))
    for (const name of Object.keys(COMPONENTS)) expect(code(name)).toContain('old-text')
    await edit(COMPONENTS, 'new-text', code)
    await edit(COMPONENTS, 'last-text', code)
  })
  it.runIf(ignoresCase)('is noticed when it is created', async () => {
    const late = {
      template: { metadata: "templateUrl: './Late.html'", file: 'src/late.html' },
      style: { metadata: "template: '', styleUrl: './Late.css'", file: 'src/late.css' },
    }
    const { root, edit } = createProject({}, late)
    const code = await serve(root, jit)
    for (const name of Object.keys(late)) expect(await code(name)).toMatch(/Late\.(html|css)/)
    await edit(late, 'new-text', code)
    await edit(late, 'last-text', code)
  })

  it.runIf(ignoresCase)('is noticed when only its case was changed', async () => {
    const metadata = "templateUrl: './page.html'"
    const { root, edit, rename } = createProject({ page: { metadata, file: 'src/page.html' } })
    const code = await serve(root, jit)
    expect(await code('page')).toContain('old-text')
    rename('src/page.html', 'src/Page.html')
    await edit({ page: { metadata, file: 'src/Page.html' } }, 'new-text', code)
    await edit({ page: { metadata, file: 'src/Page.html' } }, 'last-text', code)
  })

  // No watcher tells that the name is another one: that of macOS has an edit of the old one.
  it('is followed outside of the root when its case was changed there and in the code', async () => {
    const page = (name: string) => ({
      page: {
        metadata: `template: '', styleUrl: '../../shared/${name}.css'`,
        file: `../shared/${name}.css`,
      },
    })
    const { root, edit, rename, writeCode } = createProject(page('page'))
    const code = await serve(root, jit)
    expect(await code('page')).toContain('old-text')
    // From here on, the watcher has begun.
    await edit(page('page'), 'new-text', code)
    rename('../shared/page.css', '../shared/Page.css')
    writeCode('page', page('Page').page)
    await edit(page('Page'), 'newer-text', code)
    await edit(page('Page'), 'last-text', code)
  })

  it.runIf(ignoresAccentForm)('is watched if the names only differ in an accent', async () => {
    const cafe = {
      template: { metadata: "templateUrl: './caf\u00e9.html'", file: 'src/cafe\u0301.html' },
    }
    const { root, edit } = createProject(cafe)
    const code = await serve(root, jit)
    expect(await code('template')).toContain('old-text')
    await edit(cafe, 'new-text', code)
    await edit(cafe, 'last-text', code)
  })
})

// Vite does not load the file, as the component has its value. So only the plugin has it watched, and
// the watcher of macOS does not know the root in another case.
it.runIf(ignoresCase)(
  'a constant of a linked package is watched from a root in another case',
  async () => {
    const constant = {
      word: {
        imports: "import { WORD } from '@org/lib/word'",
        metadata: 'template: `${WORD}`',
        file: '../lib/word.ts',
        others: { '../lib/package.json': '{ "name": "@org/lib" }' },
      },
    }
    const { root, edit } = createProject(constant)
    mkdirSync(join(root, 'node_modules/@org'), { recursive: true })
    symlinkSync(join(root, '../lib'), join(root, 'node_modules/@org/lib'), 'junction')
    const code = await serve(swapCase(root), false, { emitClassMetadata: false }, true)
    expect(await code('word')).toContain('old-text')
    await edit(constant, 'new-text', code)
    await edit(constant, 'last-text', code)
  },
)
