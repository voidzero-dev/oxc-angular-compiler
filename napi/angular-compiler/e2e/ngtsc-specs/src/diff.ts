/**
 * Shows how what Oxc reports and emits differs from ngtsc in every spec that fails with Oxc.
 * Reads the results of `pnpm specs --record`.
 *
 *   pnpm specs:diff [<regex on "suite | name">]
 */
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

import { createTwoFilesPatch } from 'diff'

import { keyOf } from './expectations.ts'
import { RESULTS_DIR } from './paths.ts'
import { printGenerated } from './print.ts'
import type { Backend } from './suites.ts'
import type { SpecResult } from './worker.ts'

function readResults(backend: Backend): Map<string, SpecResult> {
  const results = JSON.parse(
    readFileSync(join(RESULTS_DIR, `${backend}.json`), 'utf8'),
  ) as SpecResult[]
  return new Map(results.map((result) => [keyOf(result.suite, result.name), result]))
}

const print = (path: string, code: string | undefined): string =>
  code === undefined ? '' : path.endsWith('.map') ? code : printGenerated(code, path)

const filter = new RegExp(process.argv[2] ?? '')
const ngtsc = readResults('ngtsc')
for (const [key, actual] of readResults('oxc')) {
  if (actual.status !== 'failed' || !filter.test(key)) continue
  console.log(`\n=== ${key}`)
  const expected = ngtsc.get(key)
  if (expected?.files === undefined || actual.files === undefined) {
    console.log('(not recorded with both backends)')
    continue
  }
  const patches = [
    ['diagnostics', expected.diagnostics.join('\n'), actual.diagnostics.join('\n')],
    ...[...new Set([...Object.keys(expected.files), ...Object.keys(actual.files)])].map((path) => [
      path,
      print(path, expected.files![path]),
      print(path, actual.files![path]),
    ]),
  ]
  for (const [name, before, after] of patches) {
    if (before === after) continue
    const patch = createTwoFilesPatch(name, name, `${before}\n`, `${after}\n`, 'ngtsc', 'oxc')
    console.log(patch.slice(patch.indexOf('---')).trimEnd())
  }
}
