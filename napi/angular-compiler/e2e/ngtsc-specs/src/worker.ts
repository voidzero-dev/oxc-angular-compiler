/**
 * Runs one shard of the bundled specs in its own process and writes what happened as JSON.
 * Started by `index.ts`; `WorkerTask` is its only argument.
 */
import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

import Jasmine from 'jasmine'
import ts from 'typescript'

import { MockFileSystem } from './upstream.ts'

export interface WorkerTask {
  suites: { name: string; cwd: string }[]
  specsDir: string
  cwdDir: string
  /** The shard to run: the specs whose index modulo `shards` is `shard`. */
  shard: number
  shards: number
  /** Only run specs whose name matches. */
  filter?: string
  /** Also report the files every spec emits. */
  record: boolean
  out: string
}

export interface SpecResult {
  suite: string
  name: string
  status: 'passed' | 'failed' | 'skipped'
  /** Milliseconds. */
  duration: number
  messages: string[]
  /** What the spec's compilations reported: `<code> <file>:<line>:<column> <message>`. */
  diagnostics: string[]
  /** What they emitted, by path. */
  files?: Record<string, string>
}

interface SuiteMetadata {
  id: string
  description: string
  children?: SuiteMetadata[]
}

/**
 * `runInEachFileSystem` declares every spec for four mock file systems. They cover the path
 * handling of ngtsc's own file system layer, which Oxc has no counterpart of, so one is enough.
 */
const FILE_SYSTEM = /^<<FileSystem: (.+)>>\/\d+$/

/** The specs below a suite, named without the counters upstream adds to make names unique. */
function* specsBelow(
  node: SuiteMetadata,
  parents: string[] = [],
): Generator<{ id: string; name: string }> {
  const fileSystem = FILE_SYSTEM.exec(node.description)
  if (fileSystem && fileSystem[1] !== 'Native') return
  const path = fileSystem
    ? parents
    : [...parents, node.description.replace(/^(\[.+\])\/\d+$/, '$1').trim()]
  if (node.children === undefined) yield { id: node.id, name: path.join(' ') }
  for (const child of node.children ?? []) yield* specsBelow(child, path)
}

declare global {
  /** Called with the diagnostics of every compilation; see `prepare.ts`. */
  var onDiagnostics: ((diagnostics: readonly ts.Diagnostic[]) => void) | undefined
}

function formatDiagnostic({ code, file, start, messageText }: ts.Diagnostic): string {
  // Angular's codes are `-99` followed by the documented number.
  const name = code < 0 ? `NG${String(code).slice(3)}` : code === 0 ? 'no code' : `TS${code}`
  let location = ''
  if (file !== undefined && start !== undefined) {
    const { line, character } = file.getLineAndCharacterOfPosition(start)
    location = ` ${file.fileName}:${line + 1}:${character + 1}`
  }
  return `${name}${location} ${ts.flattenDiagnosticMessageText(messageText, '\n')}`
}

async function main(task: WorkerTask): Promise<void> {
  const runner = new Jasmine({ projectBaseDir: task.cwdDir })
  const { env } = runner
  runner.clearReporters()
  env.configure({ random: false })
  jasmine.DEFAULT_TIMEOUT_INTERVAL = 120_000

  const specs = new Map<string, { suite: string; name: string }>()
  const seen = new Map<string, number>()
  let topLevelSuites = 0
  for (const { name: suite, cwd } of task.suites) {
    process.chdir(join(task.cwdDir, cwd))
    await import(pathToFileURL(join(task.specsDir, `${suite}.mjs`)).href)
    const children = (env.topSuite() as unknown as SuiteMetadata).children!
    for (const node of children.slice(topLevelSuites)) {
      for (const { id, name } of specsBelow(node)) {
        // Upstream has a few specs with the same name; number them in the order they are declared.
        const count = (seen.get(`${suite} ${name}`) ?? 0) + 1
        seen.set(`${suite} ${name}`, count)
        specs.set(id, { suite, name: count === 1 ? name : `${name} (${count})` })
      }
    }
    topLevelSuites = children.length
  }

  const filter = task.filter === undefined ? undefined : new RegExp(task.filter)
  const selected = [...specs]
    .filter(([, { suite, name }]) => !filter || filter.test(`${suite} ${name}`))
    .filter((_, index) => index % task.shards === task.shard)
    .map(([id]) => id)

  const results: SpecResult[] = []
  let diagnostics: string[] = []
  let files: Record<string, string> = {}
  globalThis.onDiagnostics = (reported) => diagnostics.push(...reported.map(formatDiagnostic))
  if (task.record) {
    const prototype = MockFileSystem.prototype
    const original = Object.getOwnPropertyDescriptor(prototype, 'writeFile')!
      .value as MockFileSystem['writeFile']
    prototype.writeFile = function (path, data, ...rest) {
      if (path.startsWith('/built/')) files[path] = String(data)
      original.call(this, path, data, ...rest)
    }
  }
  // Diagnostics that specs print on purpose would drown the report.
  const { error, warn, log } = console
  if (process.env.SPECS_VERBOSE !== '1') console.error = console.warn = console.log = () => {}
  const failSuite = ({ failedExpectations }: jasmine.CustomReporterResult) => {
    // Specs are missing then, because a `describe` threw.
    for (const { message, stack } of failedExpectations ?? []) {
      process.exitCode = 1
      error(`${message}\n${stack ?? ''}`)
    }
  }
  env.addReporter({
    suiteDone: failSuite,
    jasmineDone: failSuite as (result: unknown) => void,
    specStarted() {
      diagnostics = []
      files = {}
    },
    specDone(result) {
      const spec = specs.get(result.id)
      if (spec === undefined || result.status === 'excluded') return
      results.push({
        ...spec,
        status:
          result.status === 'passed' ? 'passed' : result.status === 'failed' ? 'failed' : 'skipped',
        duration: result.duration ?? 0,
        messages: result.failedExpectations.map(({ message, stack }) =>
          // The stack helps for exceptions only; a failed expectation says it all.
          message.startsWith('Expected') ? message : `${message}\n${stack ?? ''}`,
        ),
        diagnostics,
        ...(task.record && { files }),
      })
    },
  })
  if (selected.length > 0) await env.execute(selected as unknown as jasmine.Suite[])
  Object.assign(console, { error, warn, log })
  writeFileSync(task.out, JSON.stringify({ selected: selected.length, results }))
}

await main(JSON.parse(process.argv[2]))
