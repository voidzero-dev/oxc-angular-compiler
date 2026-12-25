/**
 * Runs Angular's own compiler specs, with ngtsc and with Oxc behind them. See README.md.
 *
 *   pnpm specs [ngtsc|oxc ...] [--suite <regex>] [--filter <regex>] [--jobs <n>] [--update] [--record]
 */
import { spawn } from 'node:child_process'
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { availableParallelism } from 'node:os'
import { join } from 'node:path'
import { parseArgs } from 'node:util'

import {
  CATEGORIES,
  keyOf,
  keysOf,
  readExpectations,
  updateExpectations,
  writeExpectations,
  type KnownFailures,
} from './expectations.ts'
import {
  ANGULAR_DIR,
  CWD_DIR,
  PACKAGES_FILE,
  RESULTS_DIR,
  RUNFILES_DIR,
  SPECS_DIR,
  WORK_DIR,
} from './paths.ts'
import { prepare } from './prepare.ts'
import { SUITES, type Backend, type Suite } from './suites.ts'
import type { SpecResult, WorkerTask } from './worker.ts'

const { values: args, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    suite: { type: 'string' },
    filter: { type: 'string' },
    jobs: { type: 'string', default: String(availableParallelism()) },
    update: { type: 'boolean', default: false },
    record: { type: 'boolean', default: false },
  },
})
const BACKENDS: string[] = ['ngtsc', 'oxc'] satisfies Backend[]
const unknown = positionals.find((name) => !BACKENDS.includes(name))
if (unknown !== undefined) throw new Error(`Unknown backend: ${unknown}`)
const backends = (positionals.length > 0 ? positionals : BACKENDS) as Backend[]
const jobs = Number(args.jobs)
/** Whether every spec runs, so that a known failure that did not run no longer exists. */
const isFullRun = args.suite === undefined && args.filter === undefined
const suites = SUITES.filter(
  ({ name }) => args.suite === undefined || new RegExp(args.suite).test(name),
)

const { version: angularVersion } = JSON.parse(
  readFileSync(join(ANGULAR_DIR, 'package.json'), 'utf8'),
) as { version: string }

/** Runs one shard and returns its results. */
async function runWorker(
  backend: Backend,
  runfiles: Suite['runfiles'],
  task: WorkerTask,
): Promise<SpecResult[]> {
  rmSync(task.out, { force: true })
  const child = spawn(
    process.execPath,
    ['--enable-source-maps', join(SPECS_DIR, 'worker.mjs'), JSON.stringify(task)],
    {
      stdio: ['ignore', 'inherit', 'inherit'],
      env: {
        ...process.env,
        // Where upstream's specs look for the packages Bazel gives them.
        JS_BINARY__RUNFILES: join(RUNFILES_DIR, runfiles),
        NG_COMPILER_BACKEND: backend,
        OXC_SPECS_ANGULAR_VERSION: angularVersion,
        OXC_SPECS_PACKAGES: PACKAGES_FILE,
      },
    },
  )
  const exitCode = await new Promise<number | null>((resolve, reject) => {
    child.on('error', reject)
    child.on('exit', resolve)
  })
  if (exitCode !== 0 || !existsSync(task.out)) {
    throw new Error(`The worker for ${task.out} failed: ${exitCode ?? 'killed'}`)
  }
  const { selected, results } = JSON.parse(readFileSync(task.out, 'utf8')) as {
    selected: number
    results: SpecResult[]
  }
  if (selected !== results.length) {
    throw new Error(`${task.out}: ${selected} specs selected, but only ${results.length} ran`)
  }
  return results
}

async function runBackend(backend: Backend): Promise<SpecResult[]> {
  const targets = Map.groupBy(
    suites.filter((suite) => suite.backends.includes(backend)),
    ({ runfiles }) => runfiles,
  )
  const queue: (() => Promise<void>)[] = []
  const results: SpecResult[] = []
  for (const [runfiles, targetSuites] of targets) {
    for (let shard = 0; shard < jobs; shard++) {
      queue.push(async () => {
        const shardResults = await runWorker(backend, runfiles, {
          suites: targetSuites.map(({ name, cwd }) => ({ name, cwd })),
          specsDir: SPECS_DIR,
          cwdDir: CWD_DIR,
          shard,
          shards: jobs,
          filter: args.filter,
          record: args.record,
          out: join(RESULTS_DIR, `${backend}-${runfiles}-${shard}.json`),
        })
        results.push(...shardResults)
      })
    }
  }
  await Promise.all(
    Array.from({ length: jobs }, async () => {
      for (let run = queue.shift(); run !== undefined; run = queue.shift()) await run()
    }),
  )
  return results.sort((a, b) => (keyOf(a.suite, a.name) < keyOf(b.suite, b.name) ? -1 : 1))
}

function printSpecs(title: string, specs: { suite: string; name: string; messages?: string[] }[]) {
  if (specs.length === 0) return
  console.log(`\n${title}:`)
  for (const { suite, name, messages } of specs) {
    console.log(`  ${keyOf(suite, name)}`)
    if (messages) console.log(messages.join('\n').slice(0, 2000).replace(/^/gm, '      '))
  }
}

/** How many specs fail for each reason. */
function printGroups(groups: KnownFailures[], results: SpecResult[]): void {
  const failing = new Set(
    results
      .filter(({ status }) => status === 'failed')
      .map(({ suite, name }) => keyOf(suite, name)),
  )
  const rows = groups
    .map(({ id, category, specs }) => {
      const count = keysOf(specs).filter((key) => failing.has(key)).length
      return [id, { category, specs: count }] as const
    })
    .filter(([, { specs }]) => specs > 0)
    .sort(([, a], [, b]) => b.specs - a.specs)
  if (rows.length > 0) console.table(Object.fromEntries(rows))
}

/** Compares the results with the known failures. Returns whether they match. */
function check(backend: Backend, results: SpecResult[]): boolean {
  const groups = readExpectations(backend)
  const known = new Map<string, Set<KnownFailures['category']>>()
  for (const { category, specs } of groups) {
    for (const key of keysOf(specs)) known.set(key, (known.get(key) ?? new Set()).add(category))
  }
  const status = new Map(results.map((result) => [keyOf(result.suite, result.name), result.status]))

  const columns = ['passed', 'known', 'regressed', 'skipped', ...CATEGORIES] as const
  const table: Record<string, Record<(typeof columns)[number], number>> = {}
  const count = (suite: string, column: (typeof columns)[number]) => {
    for (const row of [suite, 'total']) {
      table[row] ??= Object.fromEntries(columns.map((name) => [name, 0])) as (typeof table)[string]
      table[row][column]++
    }
  }

  const regressions: SpecResult[] = []
  const unexpectedPasses: SpecResult[] = []
  const untriaged: SpecResult[] = []
  for (const result of results) {
    const categories = known.get(keyOf(result.suite, result.name))
    if (result.status === 'failed' && categories === undefined) {
      count(result.suite, 'regressed')
      regressions.push(result)
    } else if (result.status === 'failed') {
      count(result.suite, 'known')
      for (const category of categories!) {
        if (category === 'untriaged') untriaged.push(result)
        else count(result.suite, category)
      }
    } else {
      count(result.suite, result.status)
      if (result.status === 'passed' && categories !== undefined) unexpectedPasses.push(result)
    }
  }
  const stale = isFullRun
    ? groups
        .flatMap(({ specs }) =>
          Object.entries(specs).flatMap(([suite, names]) => names.map((name) => ({ suite, name }))),
        )
        .filter(({ suite, name }) => (status.get(keyOf(suite, name)) ?? 'skipped') === 'skipped')
    : []

  const { total, ...rows } = table
  console.log(`\n${backend}`)
  console.table({ ...rows, total })
  printGroups(groups, results)

  if (args.update) {
    const updated = updateExpectations(
      groups,
      (suite, name) => {
        const state = status.get(keyOf(suite, name))
        return state === 'failed' || (state === undefined && !isFullRun)
      },
      regressions,
    )
    writeExpectations(backend, updated)
    console.log(`Updated the known failures; ${regressions.length} new ones need a reason.`)
    return regressions.length + untriaged.length === 0
  }
  printSpecs('Specs that fail and are not known to', regressions)
  printSpecs(
    'Known failures that pass now (remove them with --update)',
    unexpectedPasses.map(({ suite, name }) => ({ suite, name })),
  )
  printSpecs('Known failures that do not exist or are skipped (remove them with --update)', stale)
  printSpecs(
    'Known failures without a category',
    untriaged.map(({ suite, name }) => ({ suite, name })),
  )
  return regressions.length + unexpectedPasses.length + stale.length + untriaged.length === 0
}

/** Makes sure no other run uses the work directory, which every run prepares again. */
function lockWorkDir(): void {
  const lock = join(WORK_DIR, 'running')
  if (existsSync(lock)) {
    const pid = Number(readFileSync(lock, 'utf8'))
    let isRunning = true
    try {
      process.kill(pid, 0)
    } catch {
      isRunning = false
    }
    if (isRunning) throw new Error(`Process ${pid} already runs the specs in ${WORK_DIR}`)
    rmSync(lock, { force: true })
  }
  writeFileSync(lock, String(process.pid), { flag: 'wx' })
  process.on('exit', () => rmSync(lock, { force: true }))
}

mkdirSync(RESULTS_DIR, { recursive: true })
lockWorkDir()
await prepare(suites)
let ok = true
for (const backend of backends) {
  const start = performance.now()
  const results = await runBackend(backend)
  if (results.length === 0) throw new Error(`No spec of the ${backend} backend was selected`)
  writeFileSync(join(RESULTS_DIR, `${backend}.json`), JSON.stringify(results, null, 1))
  ok = check(backend, results) && ok
  console.log(`${results.length} specs in ${((performance.now() - start) / 1000).toFixed(1)} s`)
}
process.exitCode = ok ? 0 : 1
