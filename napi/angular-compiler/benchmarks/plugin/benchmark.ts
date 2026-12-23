/**
 * Times the transform hooks of the Vite plugin on the files of a directory,
 * without a bundler: a build (or, with `--serve`, a page load) that hands them
 * over a number of files at once.
 *
 * Usage:
 *   pnpm exec oxnode benchmarks/plugin/benchmark.ts DIR... [options]
 *
 *   --serve            Transform as the dev server does
 *   --concurrency=N    Files in flight at once (default: 64)
 *   --iterations=N     Runs, each with new plugins; the best counts (default: 3)
 *   --hash             Also print a hash of the outputs
 *
 * `.ts` files are compiled; of `node_modules`, `.js` and `.mjs` files are
 * linked, optimized and downleveled, each from the file as it is.
 */
import { createHash } from 'node:crypto'
import { existsSync, readdirSync, readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { performance } from 'node:perf_hooks'

import { type Plugin, resolveConfig } from 'vite'

import { angular } from '../../vite-plugin/index.js'

type Pattern = RegExp | string | Pattern[] | { include?: Pattern; exclude?: Pattern } | undefined

const flags = new Map<string, string>()
const dirs: string[] = []
for (const arg of process.argv.slice(2)) {
  const [, name, value] = /^--([^=]+)(?:=(.*))?$/.exec(arg) ?? []
  if (name) flags.set(name, value ?? '')
  else dirs.push(resolve(arg))
}
const command = flags.has('serve') ? 'serve' : 'build'
const concurrency = Number(flags.get('concurrency') ?? 64)
const iterations = Number(flags.get('iterations') ?? 3)

function matches(pattern: Pattern, text: string): boolean {
  if (pattern === undefined) return true
  if (typeof pattern === 'string') return text.includes(pattern)
  if (pattern instanceof RegExp) return pattern.test(text)
  if (Array.isArray(pattern)) return pattern.some((one) => matches(one, text))
  if (pattern.exclude !== undefined && matches(pattern.exclude, text)) return false
  return matches(pattern.include, text)
}

function filesOf(dir: string): string[] {
  const inPackage = dir.includes('node_modules')
  const files: string[] = []
  for (const entry of readdirSync(dir, { withFileTypes: true, recursive: true })) {
    if (!entry.isFile()) continue
    const file = join(entry.parentPath, entry.name)
    const wanted = inPackage
      ? /\.m?js$/.test(file)
      : /\.ts$/.test(file) && !/\.(d|spec|stories|mock)\.ts$|node_modules/.test(file)
    if (wanted) files.push(file)
  }
  return files.sort()
}

interface Totals {
  files: number
  wall: number
  cpu: number
  main: number
  hash: string
}

async function run(
  root: string,
  files: Array<[string, string]>,
  inPackage: boolean,
): Promise<Map<string, Totals>> {
  const tsconfig = join(root, 'tsconfig.json')
  const mode = command === 'build' ? 'production' : 'development'
  const plugins = angular({
    ...(existsSync(tsconfig) && { tsconfig }),
    workspaceRoot: root,
    // `async` is downleveled after TypeScript is stripped, which nothing does
    // here: in packages only.
    zoneless: !inPackage,
  }).filter((plugin) => plugin.apply === undefined || plugin.apply === command)
  const config = await resolveConfig(
    { configFile: false, root, logLevel: 'silent', css: { transformer: 'lightningcss' } },
    command,
  )
  const call = (hook: any, context: unknown, ...args: unknown[]) =>
    (typeof hook === 'function' ? hook : hook?.handler)?.call(context, ...args)
  const totals = new Map<string, Totals>()
  for (const plugin of plugins) {
    await call(plugin.config, {}, { mode }, { command, mode })
    await call(plugin.configResolved, {}, config)
    if (command === 'serve') {
      await call(
        plugin.configureServer,
        {},
        {
          watcher: { add() {}, on() {} },
          ws: { send() {}, on() {} },
          moduleGraph: { getModuleById() {}, invalidateModule() {} },
          middlewares: { use() {} },
          config,
        },
      )
    }
    await call(plugin.buildStart, {}, {})
    const { transform } = plugin
    if (!transform || typeof transform === 'function') continue
    const { id, code } = (transform.filter ?? {}) as { id?: Pattern; code?: Pattern }
    const wanted = files.filter(([file, text]) => matches(id, file) && matches(code, text))
    const outputs = Array.from<string>({ length: wanted.length })
    let next = 0
    const work = async () => {
      while (next < wanted.length) {
        const index = next++
        const [file, text] = wanted[index]
        const context = {
          environment: { name: 'client', config },
          addWatchFile() {},
          warn() {},
          error(message: unknown) {
            throw message
          },
        }
        try {
          const result = await call(transform, context, text, file, {})
          outputs[index] = result?.code ?? ''
        } catch (error) {
          outputs[index] = `error: ${error}`
        }
      }
    }
    const cpu = process.cpuUsage()
    const loop = performance.eventLoopUtilization()
    const start = performance.now()
    await Promise.all(Array.from({ length: concurrency }, work))
    const wall = performance.now() - start
    const { user, system } = process.cpuUsage(cpu)
    totals.set(plugin.name, {
      files: wanted.length,
      wall,
      cpu: (user + system) / 1000,
      main: performance.eventLoopUtilization(loop).active,
      hash: createHash('sha256').update(outputs.join('\0')).digest('hex').slice(0, 12),
    })
  }
  return totals
}

for (const dir of dirs) {
  const files = filesOf(dir).map((file): [string, string] => [file, readFileSync(file, 'utf8')])
  const inPackage = dir.includes('node_modules')
  const root = inPackage ? process.cwd() : dir
  const best = new Map<string, Totals>()
  for (let iteration = 0; iteration < iterations; iteration++) {
    for (const [name, totals] of await run(root, files, inPackage)) {
      const known = best.get(name)
      if (!known || totals.wall < known.wall) best.set(name, totals)
    }
  }
  console.log(`\n${dir} (${command}, ${files.length} files)`)
  console.log('plugin                                 files   wall ms    CPU ms   main ms')
  for (const [name, { files, wall, cpu, main, hash }] of best) {
    if (files === 0) continue
    const numbers = [wall, cpu, main].map((ms) => ms.toFixed(0).padStart(9)).join(' ')
    const suffix = flags.has('hash') ? `  ${hash}` : ''
    console.log(`${name.padEnd(36)} ${String(files).padStart(7)} ${numbers}${suffix}`)
  }
}
// Vite's preprocessor workers, which nothing closes here, keep the process.
process.exit()
