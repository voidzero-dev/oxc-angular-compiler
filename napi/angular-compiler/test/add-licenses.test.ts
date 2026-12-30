/** The packages pass on the licenses of what is in them. */
import { execFileSync } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { expect, it, onTestFinished } from 'vitest'

const packageDir = join(import.meta.dirname, '..')

// Cargo may have to download the crates of the other platform first.
it('adds the licenses to all packages with the binding', { timeout: 120_000 }, () => {
  const npm = mkdtempSync(join(tmpdir(), 'npm-'))
  onTestFinished(() => rmSync(npm, { recursive: true, force: true, maxRetries: 5 }))
  for (const platform of ['linux-x64-gnu', 'win32-arm64-msvc']) {
    mkdirSync(join(npm, platform))
    const files = [`angular-compiler.${platform}.node`]
    const manifest = { name: platform, files, license: 'MIT' }
    writeFileSync(join(npm, platform, 'package.json'), JSON.stringify(manifest))
  }
  // Twice does no harm.
  for (let i = 0; i < 2; i++) {
    execFileSync(process.execPath, [join(packageDir, 'add-licenses.ts'), npm])
  }
  for (const platform of ['linux-x64-gnu', 'win32-arm64-msvc']) {
    const manifest = JSON.parse(readFileSync(join(npm, platform, 'package.json'), 'utf8'))
    expect(manifest).toEqual({
      name: platform,
      files: [
        `angular-compiler.${platform}.node`,
        'LICENSE',
        'licenses/README.md',
        'licenses/tsrs/LICENSE',
        'licenses/tsrs/NOTICE',
        'licenses/rust-crates.txt',
      ],
      license: 'MIT AND Apache-2.0',
    })
    for (const file of manifest.files.slice(1)) {
      expect(existsSync(join(npm, platform, file))).toBe(true)
    }

    const texts = readFileSync(join(npm, platform, 'licenses/rust-crates.txt'), 'utf8')
      .split(`\n${'-'.repeat(80)}\n\n`)
      .map((text) => /^(.+)\n\n([^]+)$/.exec(text)!)
    const licenseOf = (name: string) =>
      texts.filter(([, crates]) => crates!.includes(name)).map(([, , text]) => text)
    // Of a crate without a license file, and of the C code in a crate.
    expect(licenseOf('oxc_parser ')).toEqual([expect.stringMatching(/^Copyright[^]+Permission is/)])
    expect(licenseOf('libmimalloc-sys2 ').join()).toContain('Microsoft Corporation')
    expect(licenseOf('Rust standard library')).toHaveLength(1)
    // The Apache license, not the GPL.
    expect(licenseOf('self_cell ')).toEqual([expect.stringContaining('Apache License')])
    expect(licenseOf('windows-sys ').length > 0).toBe(platform.startsWith('win32'))
    // Not of what only runs in a build, and of tsrs in its own files.
    for (const crate of ['tsrs_core ', 'syn ', 'napi-build ']) expect(licenseOf(crate)).toEqual([])
  }
})

it('has the licenses in the package of the plugin', () => {
  const { files, license } = JSON.parse(readFileSync(join(packageDir, 'package.json'), 'utf8'))
  expect(license).toBe('MIT AND Apache-2.0')
  expect(files).toContain('licenses/**/*')
  // npm takes the `LICENSE` of the package's directory only, whatever `files` says.
  const read = (path: string) => readFileSync(join(packageDir, path), 'utf8')
  expect(read('LICENSE')).toBe(read('../../LICENSE'))
})
