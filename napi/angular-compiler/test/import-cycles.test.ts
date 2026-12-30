/**
 * Two files that import each other, in the dev server. Each file is a module of its own there, so
 * a class of the other file may not exist yet when a file runs, and reading it is an error.
 */
import { execFileSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

import { createServer } from 'vite'
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest'

import { angular } from '../vite-plugin/index.js'

vi.setConfig({ testTimeout: 60_000 })

const FILES = {
  // An NgModule, and components that need it.
  module: `
import { NgModule } from '@angular/core';
import { Card, Other } from './card';
@NgModule({ declarations: [Card, Other], exports: [Card] }) export class CardModule {}
`,
  card: `
import { Component } from '@angular/core';
import { CardModule } from './module';
@Component({ selector: 'app-other', template: '', standalone: false }) export class Other {}
@Component({ selector: 'app-card', template: '<app-other />', standalone: false }) export class Card {
  module = CardModule;
}
`,
  // A child that injects its parent, which has a query for it.
  parent: `
import { Component, ViewChild, forwardRef } from '@angular/core';
import { Child } from './child';
@Component({ selector: 'app-parent', template: '<app-child />', imports: [forwardRef(() => Child)] })
export class Parent { @ViewChild(Child) child!: Child }
`,
  child: `
import { Component } from '@angular/core';
import { Parent } from './parent';
@Component({ selector: 'app-child', template: '' }) export class Child {
  constructor(readonly parent: Parent) {}
}
`,
}

// In the package, for its `@angular/core`.
const TMP = join(fileURLToPath(new URL('.', import.meta.url)), '.import-cycles-tmp')
let root: string

/** Compiles the files in a dev server, and writes them for Node, which has no server of its own. */
beforeAll(async () => {
  mkdirSync(TMP, { recursive: true })
  root = mkdtempSync(join(TMP, 'app-'))
  for (const [name, code] of Object.entries(FILES)) writeFileSync(join(root, `${name}.ts`), code)
  const compiled = new Map<string, string>()
  const server = await createServer({
    root,
    configFile: false,
    logLevel: 'silent',
    appType: 'custom',
    server: { middlewareMode: true, ws: false },
    optimizeDeps: { noDiscovery: true },
    plugins: [
      // Else a component asks the server for updates.
      angular({ liveReload: false }),
      {
        name: 'read-compiled-files',
        enforce: 'post',
        transform: (code, id) => void compiled.set(id.replace(/^.*\/|\.ts$/g, ''), code),
      },
    ],
  })
  try {
    for (const name of Object.keys(FILES)) {
      await server.environments.client.transformRequest(`/${name}.ts`)
      const code = compiled.get(name)!.replace(/(from ['"]\.\/\w+)/g, '$1.mjs')
      writeFileSync(join(root, `${name}.mjs`), code)
    }
  } finally {
    await server.close()
  }
}, 60_000)

afterAll(() => rmSync(TMP, { recursive: true, force: true, maxRetries: 5 }))

/** What `expression` gives after both files ran, `first` before `second`. */
function run(first: string, second: string, expression: string): unknown {
  // Vitest loads modules in its own way, which has `undefined` for a class that does not exist yet.
  const script = `
import '@angular/compiler';
const m = { ...(await import('./${first}.mjs')), ...(await import('./${second}.mjs')) };
console.log(JSON.stringify(${expression}));
`
  const output = execFileSync(process.execPath, ['--input-type=module', '-e', script], {
    cwd: root,
    encoding: 'utf8',
  })
  return JSON.parse(output)
}

describe('files that import each other in dev', () => {
  it.each([
    ['card', 'module'],
    ['module', 'card'],
  ])('can be a component and its NgModule, with %s before %s', (first, second) => {
    const names = `{
      used: m.Card.ɵcmp.directiveDefs().map((definition) => definition.type.name),
      // What TestBed reads.
      declared: m.CardModule.decorators[0].args[0].declarations.map((type) => type.name),
    }`
    expect(run(first, second, names)).toEqual({
      used: ['Card', 'Other'],
      declared: ['Card', 'Other'],
    })
  })

  it.each([
    ['child', 'parent'],
    ['parent', 'child'],
  ])('can be a child and a parent with a query, with %s before %s', (first, second) => {
    const names = `{
      used: m.Parent.ɵcmp.directiveDefs().map((definition) => definition.type.name),
      queried: m.Parent.propDecorators.child[0].args[0].name,
      injected: m.Child.ctorParameters()[0].type.name,
    }`
    expect(run(first, second, names)).toEqual({
      used: ['Parent', 'Child'],
      queried: 'Child',
      injected: 'Parent',
    })
  })
})
