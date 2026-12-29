import { readFileSync } from 'node:fs'

import { expect, it } from 'vitest'

import * as binding from '../index.js'

it('names only functions that exist in the comments of index.d.ts', () => {
  const types = readFileSync(new URL('../index.d.ts', import.meta.url), 'utf8')
  const names = new Set(types.match(/\b[a-z][A-Za-z]+Sync\b/g))
  expect([...names].filter((name) => !(name in binding))).toEqual([])
})
