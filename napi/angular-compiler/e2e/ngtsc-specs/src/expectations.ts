import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

import { EXPECTATIONS_DIR } from './paths.ts'
import type { Backend } from './suites.ts'

/**
 * Why a spec is known to fail.
 *
 * - `needs-type-checker`: it asks for a diagnostic, or information, that only type checking gives,
 *   or that ngtsc finds in that phase with the directives of the whole program.
 * - `api-not-applicable`: it tests an API of ngtsc's that Oxc has no counterpart of, such as docs
 *   extraction, the indexer, the `xi18n` command or the reuse of a `ts.Program`.
 * - `cosmetic`: the output differs only in how the same syntax is printed. `print.ts` should make
 *   this impossible, so the reason has to say what it cannot normalise.
 * - `DIVERGENCE`: Oxc behaves differently from ngtsc.
 */
export const CATEGORIES = [
  'needs-type-checker',
  'api-not-applicable',
  'cosmetic',
  'DIVERGENCE',
] as const

/** Where `--update` puts new failures. A run fails as long as there are any. */
const UNTRIAGED = 'untriaged'

/** Specs that fail for the same reason. A spec is in several groups when it has several. */
export interface KnownFailures {
  id: string
  category: (typeof CATEGORIES)[number] | typeof UNTRIAGED
  reason: string
  /** Spec names by suite. */
  specs: Record<string, string[]>
}

const fileOf = (backend: Backend): string => join(EXPECTATIONS_DIR, `${backend}.json`)

export function readExpectations(backend: Backend): KnownFailures[] {
  const file = fileOf(backend)
  if (!existsSync(file)) return []
  const groups = JSON.parse(readFileSync(file, 'utf8')) as KnownFailures[]
  for (const { id, category, reason, specs } of groups) {
    const seen = new Set<string>()
    if (category !== UNTRIAGED && !CATEGORIES.includes(category)) {
      throw new Error(`${file}: "${id}" has the unknown category "${category}"`)
    }
    if (reason === '') throw new Error(`${file}: "${id}" needs a reason`)
    for (const key of keysOf(specs)) {
      if (seen.has(key)) throw new Error(`${file}: "${id}" lists a spec twice: ${key}`)
      seen.add(key)
    }
  }
  return groups
}

export function writeExpectations(backend: Backend, groups: KnownFailures[]): void {
  const sorted = groups
    .map((group) => ({
      ...group,
      specs: Object.fromEntries(
        Object.entries(group.specs)
          .filter(([, names]) => names.length > 0)
          .sort(([a], [b]) => (a < b ? -1 : 1))
          .map(([suite, names]) => [suite, names.toSorted()]),
      ),
    }))
    .filter(({ specs }) => Object.keys(specs).length > 0)
  writeFileSync(fileOf(backend), `${JSON.stringify(sorted, null, 2)}\n`)
}

export const keyOf = (suite: string, name: string): string => `${suite} | ${name}`

export function keysOf(specs: KnownFailures['specs']): string[] {
  return Object.entries(specs).flatMap(([suite, names]) => names.map((name) => keyOf(suite, name)))
}

/** Drops what no longer fails and adds what does, for a person to sort into groups. */
export function updateExpectations(
  groups: KnownFailures[],
  isFailing: (suite: string, name: string) => boolean,
  regressions: { suite: string; name: string }[],
): KnownFailures[] {
  const updated = groups.map((group) => ({
    ...group,
    specs: Object.fromEntries(
      Object.entries(group.specs).map(([suite, names]) => [
        suite,
        names.filter((name) => isFailing(suite, name)),
      ]),
    ),
  }))
  if (regressions.length === 0) return updated
  let untriaged = updated.find(({ category }) => category === UNTRIAGED)
  if (untriaged === undefined) {
    untriaged = { id: UNTRIAGED, category: UNTRIAGED, reason: 'Find out why.', specs: {} }
    updated.push(untriaged)
  }
  for (const { suite, name } of regressions) (untriaged.specs[suite] ??= []).push(name)
  return updated
}
