/**
 * What the type checker costs those who do not use it: nothing of it is there when the binding is
 * loaded. It reserves a range of addresses and starts threads with the first check.
 */
import { spawnSync } from 'node:child_process'

import { expect, it } from 'vitest'

import { createProject } from './type-check-project.js'

const binding = new URL('../index.js', import.meta.url).href

/** Runs a module that returns something as JSON. */
function run<T>(code: string): T {
  const { stdout, stderr } = spawnSync(
    process.execPath,
    [
      '--input-type=module',
      '--eval',
      `console.log(JSON.stringify(await (async () => {${code}})()))`,
    ],
    { encoding: 'utf8' },
  )
  if (!stdout) throw new Error(stderr)
  return JSON.parse(stdout)
}

/** The number of threads, and whether the arena of tsrs is there: on arm64 it has no fixed place. */
const measure = `
  const { readdirSync, readFileSync } = await import('node:fs')
  const measure = () => {
    const hasArena = /^400100000000-/m.test(readFileSync('/proc/self/maps', 'utf8'))
    return { threads: readdirSync('/proc/self/task').length, hasArena }
  }`

it.runIf(process.platform === 'linux')(
  'starts no thread and reserves no memory before the first check',
  () => {
    const { tsconfig } = createProject()
    const { before, loaded, created, checked } = run<
      Record<'before' | 'loaded' | 'created' | 'checked', { threads: number; hasArena: boolean }>
    >(`${measure}
      const before = measure()
      const { TypeChecker, transformAngularFileSync } = await import(${JSON.stringify(binding)})
      transformAngularFileSync('export class A {}', 'a.ts')
      const loaded = measure()
      const checker = new TypeChecker({ tsconfig: ${JSON.stringify(tsconfig)} })
      const created = measure()
      await checker.check()
      return { before, loaded, created, checked: measure() }`)
    expect(loaded).toEqual(before)
    expect(created).toEqual(before)
    // Or this would not measure anything.
    expect(checked.hasArena).toBe(process.arch !== 'arm64')
    expect(checked.threads).toBeGreaterThan(before.threads)
  },
)
