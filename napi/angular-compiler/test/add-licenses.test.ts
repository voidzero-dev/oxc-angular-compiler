/** The packages with the binding pass on the licenses of what is in it. */
import { execFileSync } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { expect, it, onTestFinished } from 'vitest'

it('adds the licenses to all packages with the binding', () => {
  const npm = mkdtempSync(join(tmpdir(), 'npm-'))
  onTestFinished(() => rmSync(npm, { recursive: true, force: true, maxRetries: 5 }))
  for (const platform of ['linux-x64-gnu', 'win32-arm64-msvc']) {
    mkdirSync(join(npm, platform))
    const manifest = { name: platform, files: [`angular-compiler.${platform}.node`] }
    writeFileSync(join(npm, platform, 'package.json'), JSON.stringify(manifest))
  }
  const script = join(import.meta.dirname, '../add-licenses.ts')
  // Twice does no harm.
  for (let i = 0; i < 2; i++) execFileSync(process.execPath, [script, npm])
  for (const platform of ['linux-x64-gnu', 'win32-arm64-msvc']) {
    const { files } = JSON.parse(readFileSync(join(npm, platform, 'package.json'), 'utf8'))
    expect(files).toEqual([
      `angular-compiler.${platform}.node`,
      'LICENSE',
      'licenses/tsrs/LICENSE',
      'licenses/tsrs/NOTICE',
    ])
    for (const file of files.slice(1)) expect(existsSync(join(npm, platform, file))).toBe(true)
  }
})
