/**
 * Adds the licenses of what the binding links to the npm packages with the binding, which
 * `napi create-npm-dirs` makes in `npm`. Runs after `napi artifacts` (see `package.json`).
 *
 * The binding has tsrs in it, whose license (Apache 2.0) asks to pass on its LICENSE and NOTICE.
 * A test in `src/typecheck.rs` says when the copies in `licenses/tsrs` are not those of the
 * version of tsrs that the binding links. The licenses of the other crates are read from what
 * Cargo downloads for `Cargo.lock`, so this needs Cargo.
 */
import { execFileSync } from 'node:child_process'
import { cpSync, existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'

import { parseTriple } from '@napi-rs/cli'

const root = import.meta.dirname
const npm = resolve(process.argv[2] ?? join(root, 'npm'))

/** Both apply: MIT to the compiler, Apache 2.0 to tsrs and what is ported from TypeScript. */
const LICENSE = 'MIT AND Apache-2.0'

const LICENSES = ['LICENSE', 'licenses/README.md', 'licenses/tsrs/LICENSE', 'licenses/tsrs/NOTICE']
const CRATE_LICENSES = 'licenses/rust-crates.txt'

interface Crate {
  id: string
  name: string
  version: string
  license: string | null
  repository: string | null
  authors: string[]
  manifest_path: string
  /** `null` for a crate of this repository. */
  source: string | null
  targets: { kind: string[] }[]
}

interface CargoMetadata {
  packages: Crate[]
  resolve: {
    nodes: { id: string; deps: { pkg: string; dep_kinds: { kind: string | null }[] }[] }[]
  }
}

/** The crates of other projects that the binding for the Rust target `target` links. */
function linkedCrates(target: string): Crate[] {
  const manifest = join(root, 'Cargo.toml')
  const output = execFileSync(
    'cargo',
    [
      'metadata',
      '--format-version=1',
      '--locked',
      '--all-features',
      `--filter-platform=${target}`,
      `--manifest-path=${manifest}`,
    ],
    { encoding: 'utf8', maxBuffer: 2 ** 28, stdio: ['ignore', 'pipe', 'inherit'] },
  )
  const { packages, resolve } = JSON.parse(output) as CargoMetadata
  const crates = new Map(packages.map((crate) => [crate.id, crate]))
  const nodes = new Map(resolve.nodes.map((node) => [node.id, node]))
  const linked = new Set([packages.find((crate) => crate.name === 'oxc_angular_compiler_napi')!.id])
  for (const id of linked) {
    for (const { pkg, dep_kinds: kinds } of nodes.get(id)!.deps) {
      // Not what only build scripts, tests and the compiler run.
      const isLinked = kinds.some(({ kind }) => kind === null)
      const isMacro = crates.get(pkg)!.targets.some(({ kind }) => kind.includes('proc-macro'))
      if (isLinked && !isMacro) linked.add(pkg)
    }
  }
  return [...linked]
    .map((id) => crates.get(id)!)
    .filter(({ source }) => source !== null)
    .sort((a, b) => (a.name === b.name ? 0 : a.name < b.name ? -1 : 1))
}

const MIT = readFileSync(join(root, 'LICENSE'), 'utf8').replace(/^[\s\S]*?(?=Permission is)/, '')

/** The license texts in `crate`, also those of the C code and tables that it has from others. */
function licenseTexts({ name, license, repository, authors, manifest_path }: Crate): string[] {
  const directory = dirname(manifest_path)
  const files = readdirSync(directory, { recursive: true, withFileTypes: true })
    .filter((file) => file.isFile() && /^(?:licen[cs]e|copying|copyright|notice)/i.test(file.name))
    .map((file) => relative(directory, join(file.parentPath, file.name)))
    .filter((file) => !/^(?:tests?|benches|examples)[\\/]/.test(file))
    .sort()
  // Where a crate has a choice, this takes MIT, and never the GPL.
  const isChoice = /\bOR\b|\//.test(license ?? '')
  const hasMit = files.some((file) => /mit(?:\.\w+)?$/i.test(file))
  const notTaken = hasMit ? /apache|boost|bsl|copying|copyright|gpl|zlib/i : /gpl/i
  const texts = files
    .filter((file) => !(isChoice && notTaken.test(file)))
    .map((file) => readFileSync(join(directory, file), 'utf8'))
  if (texts.length > 0) return texts
  if (!/\bMIT\b/.test(license ?? '')) return [`${license}, see ${repository}\n`]
  const names = authors.map((author) => author.replace(/\s*<.*?>/, ''))
  return [`Copyright (c) ${names.join(', ') || `the authors of ${name}`}\n\n${MIT}`]
}

/** The licenses of the crates that the binding for `target` links, each text once. */
function crateLicenses(target: string): string {
  const texts = new Map<string, { text: string; crates: Set<string> }>()
  const add = (crate: string, text: string) => {
    const key = text.replace(/\W+/g, ' ').trim().toLowerCase()
    if (!texts.has(key)) texts.set(key, { text, crates: new Set() })
    texts.get(key)!.crates.add(crate)
  }
  add('Rust standard library', `Copyright (c) The Rust Project Contributors\n\n${MIT}`)
  for (const crate of linkedCrates(target)) {
    // `licenses/tsrs` has the license of these.
    if (crate.name.startsWith('tsrs_')) continue
    for (const text of licenseTexts(crate)) add(`${crate.name} ${crate.version}`, text)
  }
  return [...texts.values()]
    .map(({ text, crates }) => `${[...crates].join(', ')}\n\n${text.replaceAll('\r', '').trim()}\n`)
    .join(`\n${'-'.repeat(80)}\n\n`)
}

const { napi } = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8')) as {
  napi: { targets: string[] }
}
const targets = new Map(napi.targets.map((name) => [parseTriple(name).platformArchABI, name]))

const packages = readdirSync(npm).filter((name) => existsSync(join(npm, name, 'package.json')))
if (packages.length === 0) throw new Error(`No package in ${npm}`)

for (const name of packages) {
  const directory = join(npm, name)
  const target = targets.get(name)
  if (target === undefined) throw new Error(`${name} is not in "targets" of package.json`)
  const file = join(directory, 'package.json')
  const manifest = JSON.parse(readFileSync(file, 'utf8')) as { files: string[]; license: string }
  for (const path of LICENSES) cpSync(join(root, path), join(directory, path))
  writeFileSync(join(directory, CRATE_LICENSES), crateLicenses(target))
  manifest.license = LICENSE
  // One by one: `napi pre-publish` takes no glob or directory in the `files` of these packages.
  manifest.files = [...new Set([...manifest.files, ...LICENSES, CRATE_LICENSES])]
  writeFileSync(file, `${JSON.stringify(manifest, null, 2)}\n`)
}
