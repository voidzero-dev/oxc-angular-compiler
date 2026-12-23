/**
 * Component styles in real Vite builds.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { build, type InlineConfig, type Rolldown } from 'vite'
import { afterEach, describe, expect, it } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'

const roots: string[] = []

afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true })
})

/** Writes `files` into a new project and returns its root. */
function createProject(files: Record<string, string>): string {
  const root = realpathSync(mkdtempSync(join(tmpdir(), 'component-styles-')))
  roots.push(root)
  for (const [file, content] of Object.entries({ 'tsconfig.json': '{}', ...files })) {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), content)
  }
  return root
}

function config(root: string, options: PluginOptions = {}): InlineConfig {
  return {
    root,
    configFile: false,
    logLevel: 'silent',
    plugins: [
      angular({
        tsconfig: join(root, 'tsconfig.json'),
        workspaceRoot: root,
        zoneless: true,
        emitClassMetadata: false,
        ...options,
      }),
    ],
    build: {
      write: false,
      rolldownOptions: { input: join(root, 'main.ts'), external: [/^@angular\//] },
    },
  }
}

async function buildOutput(inline: InlineConfig) {
  const result = (await build(inline)) as Rolldown.RolldownOutput | Rolldown.RolldownOutput[]
  return [result].flat()[0]!.output
}

/** The `styles` of the only component of the bundle. */
function componentStyles(output: Awaited<ReturnType<typeof buildOutput>>): string[] {
  const chunk = output.find((file) => file.type === 'chunk')!
  const styles = /\bstyles: ?(\[(?:"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'|`(?:[^`\\]|\\.)*`|[\s,])*\])/
  return new Function(`return ${styles.exec(chunk.code)?.[1] ?? 'undefined'}`)() as string[]
}

const component = (metadata: string) => `import { Component } from '@angular/core';
@Component({ selector: 'a', template: '', ${metadata} })
export class A {}
(globalThis as any).a = A;
`

describe('component styles: minifier targets', () => {
  const css = `@media (max-width: 600px) { .a { top: 0; right: 0; bottom: 0; left: 0; color: rgba(0,0,0,.5) } }
.b { height: 100vh; height: 100dvh }
.c { .d { color: red; user-select: none } }
`

  // Vite minifies its own CSS with the same minifier.
  it.each([
    ['safari15'],
    [['chrome80', 'ios14.5', 'safari14.1']],
    ['es2020'],
    [['es6', 'node20', 'firefox30']],
    ['esnext'],
    [undefined],
  ])('gives the CSS Vite gives for cssTarget %j', async (cssTarget) => {
    const root = createProject({
      'main.ts': `import './global.css';\n${component("styleUrl: './a.css', encapsulation: 2")}`,
      'a.css': css,
      'global.css': css,
    })
    const inline = config(root)
    const output = await buildOutput({ ...inline, build: { ...inline.build, cssTarget } })
    const global = output.find((file) => file.fileName.endsWith('.css')) as Rolldown.OutputAsset
    expect(componentStyles(output)).toEqual([String(global.source).trim()])
  })

  it('lowers scoped styles for the target', async () => {
    const root = createProject({ 'main.ts': component("styleUrl: './a.css'"), 'a.css': css })
    const inline = config(root)
    const output = await buildOutput({
      ...inline,
      build: { ...inline.build, cssTarget: 'safari15' },
    })
    expect(componentStyles(output)).toEqual([
      '@media (max-width:600px){.a[_ngcontent-%COMP%]{color:#00000080;inset:0}}.b[_ngcontent-%COMP%]{height:100vh;height:100dvh}.c[_ngcontent-%COMP%] .d[_ngcontent-%COMP%]{color:red;-webkit-user-select:none;user-select:none}',
    ])
  })
})
