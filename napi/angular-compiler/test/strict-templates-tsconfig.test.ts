/**
 * The plugin passes `strictTemplates` and `fullTemplateTypeCheck` of the
 * tsconfig to the compiler: they tell where ngtsc looks for a use of a class of
 * `deferredImports` outside of its `@defer` block (NG8013).
 */
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { build } from 'vite'
import { afterAll, expect, it } from 'vitest'

import { angular } from '../vite-plugin/index.js'

const roots: string[] = []
afterAll(() =>
  roots.forEach((root) => rmSync(root, { recursive: true, force: true, maxRetries: 5 })),
)

const APP = `import {Component} from '@angular/core'
@Component({selector: 'a-cmp', template: ''}) export class A {}
@Component({
  selector: 'app',
  template: '<ng-template><a-cmp/></ng-template> @defer (name b) {<a-cmp/>}',
  deferredImports: {b: [A]},
})
export class App {}
`

async function buildApp(angularCompilerOptions: object): Promise<string> {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-strict-templates-')))
  roots.push(root)
  writeFileSync(join(root, 'tsconfig.json'), JSON.stringify({ files: [], angularCompilerOptions }))
  writeFileSync(join(root, 'app.ts'), APP)
  const plugins = [
    angular({ workspaceRoot: root, angularVersion: { major: 22, minor: 3, patch: 4 } }),
  ]
  try {
    await build({
      root,
      configFile: false,
      logLevel: 'silent',
      plugins,
      build: {
        write: false,
        lib: { entry: join(root, 'app.ts'), formats: ['es'] },
        rollupOptions: { external: /^@angular\// },
      },
    })
    return ''
  } catch (error) {
    return String(error)
  }
}

it.each([
  [{}, true],
  [{ strictTemplates: true }, true],
  [{ strictTemplates: false }, false],
])('checks the content of an ng-template with %o: %s', async (options, isChecked) => {
  const error = await buildApp(options)
  if (isChecked) expect(error).toContain("Component 'A' (used as element 'a-cmp') was imported")
  else expect(error).toBe('')
})
