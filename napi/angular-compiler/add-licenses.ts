/**
 * Adds the licenses of what the binding links to the npm packages with the binding, which
 * `napi create-npm-dirs` makes in `npm`. Runs after `napi artifacts` (see `package.json`).
 *
 * The binding has tsrs in it, whose license (Apache 2.0) asks to pass on its LICENSE and NOTICE.
 * A test in `src/typecheck.rs` says when the copies in `licenses/tsrs` are not those of the
 * version of tsrs that the binding links.
 */
import { cpSync, existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'

const root = import.meta.dirname
const npm = resolve(process.argv[2] ?? join(root, 'npm'))

/** Both apply: MIT to the compiler, Apache 2.0 to tsrs and what is ported from TypeScript. */
const LICENSE = 'MIT AND Apache-2.0'

/** One by one: `napi pre-publish` takes no glob or directory in the `files` of these packages. */
const LICENSES = ['LICENSE', 'licenses/README.md', 'licenses/tsrs/LICENSE', 'licenses/tsrs/NOTICE']

const packages = readdirSync(npm)
  .map((name) => join(npm, name))
  .filter((directory) => existsSync(join(directory, 'package.json')))
if (packages.length === 0) throw new Error(`No package in ${npm}`)

for (const directory of packages) {
  const file = join(directory, 'package.json')
  const manifest = JSON.parse(readFileSync(file, 'utf8')) as { files: string[]; license: string }
  for (const path of LICENSES) cpSync(join(root, path), join(directory, path))
  manifest.license = LICENSE
  manifest.files = [...new Set([...manifest.files, ...LICENSES])]
  writeFileSync(file, `${JSON.stringify(manifest, null, 2)}\n`)
}
