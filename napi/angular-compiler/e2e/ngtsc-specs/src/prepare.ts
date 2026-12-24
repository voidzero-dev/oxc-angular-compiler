import {
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { createRequire } from 'node:module'
import { basename, dirname, join, relative, resolve } from 'node:path'

import * as esbuild from 'esbuild'
import ts from 'typescript'

import {
  ANGULAR_DIR,
  COMPILER_CLI_DIR,
  CWD_DIR,
  HARNESS_DIR,
  PACKAGES_FILE,
  PACKAGES_DIR,
  RUNFILES_DIR,
  SPECS_DIR,
} from './paths.ts'
import type { Suite } from './suites.ts'

const require = createRequire(import.meta.url)

/**
 * Files that ask `isNgpTestMode()` where to send a compilation. They keep the question, and the
 * driver answers it.
 */
const COMPILES_THROUGH_DRIVER = new Set([
  'src/ngtsc/typecheck/testing/index.ts',
  'test/compliance/test_helpers/compile_test.ts',
  'test/ngtsc/env.ts',
  'test/ngtsc/hmr_spec.ts',
  'test/ngtsc/ngtsc_spec.ts',
])

/** Normalises both sides, but only for `compliance/full-masked`; see `normalizer.ts`. */
const MASKS_DIFFERENCES = 'test/compliance/test_helpers/expect_emit.ts'

/**
 * Files that ask `isNgpTestMode()` whether to relax what they assert, for the differences
 * upstream accepts from its own preprocessor. Oxc is held to what ngtsc does, so these get "no".
 */
const RELAXES_ASSERTIONS = new Set([
  'test/compliance/test_helpers/check_type_declarations.ts',
  MASKS_DIFFERENCES,
  'test/compliance/test_helpers/sourcemap_helpers.ts',
  'test/ngtsc/defer_spec.ts',
  'test/ngtsc/sourcemap_utils.ts',
  'test/ngtsc/template_mapping_spec.ts',
])

/** Modules replaced by the harness's own, keyed by their path in `packages/compiler-cli`. */
const REPLACED_MODULES = new Map([
  ['src/ngtsc/testing/src/ngp_test_driver.ts', 'oxc_driver.ts'],
  ['src/ngtsc/testing/src/ngp_emit_normalizer.ts', 'normalizer.ts'],
])

/** Modules replaced only for the linked compliance suite, which calls the linker itself. */
const LINKER_MODULES = new Map([
  ['../../../linker', 'linker_shim.ts'],
  ['../../../linker/babel', 'linker_shim.ts'],
  ['@babel/core', 'linker_shim.ts'],
])

function angularSources(): esbuild.Plugin {
  return {
    name: 'angular-sources',
    setup(build) {
      // `@angular/compiler`, `@angular/compiler-cli/src/...`: the submodule's sources.
      build.onResolve({ filter: /^@angular\/(compiler|compiler-cli)(\/|$)/ }, ({ path }) => {
        const target = join(PACKAGES_DIR, path.slice('@angular/'.length))
        for (const candidate of [`${target}.ts`, join(target, 'index.ts')]) {
          if (existsSync(candidate)) return { path: candidate }
        }
        return { errors: [{ text: `Cannot find ${path} in the Angular submodule` }] }
      })
      build.onResolve({ filter: /ngp_(test_driver|emit_normalizer)$/ }, ({ path, resolveDir }) => {
        const file = relative(COMPILER_CLI_DIR, resolve(resolveDir, `${path}.ts`))
        const replacement = REPLACED_MODULES.get(file)
        return replacement === undefined
          ? undefined
          : { path: join(HARNESS_DIR, 'src', replacement) }
      })
      build.onResolve({ filter: /^(\.\.\/\.\.\/\.\.\/linker(\/babel)?|@babel\/core)$/ }, (args) => {
        if (basename(args.importer) !== 'linked_compile_spec.ts') return
        return { path: join(HARNESS_DIR, 'src', LINKER_MODULES.get(args.path)!) }
      })
      // Everything else that is not a relative path comes from npm and stays outside the bundle.
      build.onResolve({ filter: /^[^./]/ }, ({ path, kind }) =>
        kind === 'entry-point' ? undefined : { path, external: true },
      )
      build.onLoad({ filter: /\.ts$/ }, ({ path }) => {
        const file = relative(COMPILER_CLI_DIR, path)
        if (file.startsWith('..')) return
        const contents = readFileSync(path, 'utf8')
        if (file === 'src/perform_compile.ts') {
          // Lets the worker see the diagnostics of every compilation.
          const recorded = contents.replace(
            /(?<=function defaultGatherDiagnostics[\s\S]*)return allDiagnostics;/,
            'globalThis.onDiagnostics?.(allDiagnostics); $&',
          )
          if (recorded === contents) return { errors: [{ text: `${file} has changed` }] }
          return { contents: recorded, loader: 'ts' }
        }
        if (!contents.includes('isNgpTestMode()') || COMPILES_THROUGH_DRIVER.has(file)) return
        if (!RELAXES_ASSERTIONS.has(file)) {
          // A new upstream use of the seam: decide which of the two lists it belongs to.
          return { errors: [{ text: `isNgpTestMode() is used in ${file}, which is not listed` }] }
        }
        const relaxes =
          file === MASKS_DIFFERENCES ? 'globalThis.masksDocumentedDifferences' : 'false'
        return { contents: contents.replaceAll('isNgpTestMode()', relaxes), loader: 'ts' }
      })
    },
  }
}

/** Bundles the specs, with the submodule's compiler in shared chunks. */
export async function bundleSpecs(suites: Suite[]): Promise<void> {
  rmSync(SPECS_DIR, { recursive: true, force: true })
  await esbuild.build({
    entryPoints: Object.fromEntries([
      ['worker', join(HARNESS_DIR, 'src/worker.ts')],
      ...suites.map((suite) => [suite.name, suite.file]),
    ]),
    outdir: SPECS_DIR,
    bundle: true,
    splitting: true,
    format: 'esm',
    platform: 'node',
    target: 'node20',
    sourcemap: 'inline',
    sourcesContent: false,
    outExtension: { '.js': '.mjs' },
    logLevel: 'warning',
    // Upstream's `expected_file_macros.ts` evaluates macros of its expected files.
    logOverride: { 'direct-eval': 'silent' },
    // Upstream compiles with these, and no tsconfig.json should be looked up in the submodule.
    tsconfigRaw: { compilerOptions: { experimentalDecorators: true, target: 'es2022' } },
    plugins: [angularSources()],
  })
}

function packageDir(name: string): string {
  let dir = dirname(require.resolve(`${name}/package.json`))
  dir = realpathSync(dir)
  return dir
}

function link(target: string, path: string): void {
  mkdirSync(dirname(path), { recursive: true })
  symlinkSync(target, path)
}

/** Links the files of a package that a type checker can read. */
function linkTypings(packageRoot: string, to: string): void {
  const visit = (dir: string): void => {
    for (const entry of readdirSync(join(packageRoot, dir), { withFileTypes: true })) {
      const file = join(dir, entry.name)
      if (entry.isDirectory()) visit(file)
      else if (entry.name === 'package.json' || /\.d\.[cm]?ts$/.test(entry.name)) {
        link(join(packageRoot, file), join(to, file))
      }
    }
  }
  visit('')
}

/** Builds the fake `@angular/common`, which upstream writes as declarations only. */
function buildFakeCommon(to: string): void {
  const from = join(COMPILER_CLI_DIR, 'src/ngtsc/testing/fake_common')
  const exports: Record<string, { types: string; default: string }> = {}
  for (const entry of ['', 'http']) {
    const file = join(from, entry, 'index.ts')
    const { outputText } = ts.transpileDeclaration(readFileSync(file, 'utf8'), {
      fileName: file,
      compilerOptions: { target: ts.ScriptTarget.ES2022 },
    })
    mkdirSync(join(to, entry), { recursive: true })
    writeFileSync(join(to, entry, 'index.d.ts'), outputText)
    writeFileSync(join(to, entry, 'index.js'), 'export {}\n')
    const dir = entry && `/${entry}`
    exports[`.${dir}`] = { types: `.${dir}/index.d.ts`, default: `.${dir}/index.js` }
  }
  const manifest = JSON.parse(readFileSync(join(from, 'package.json'), 'utf8'))
  writeFileSync(join(to, 'package.json'), JSON.stringify({ ...manifest, exports }, null, 2))
}

/**
 * Lays out the packages the specs load into their mock file systems like Bazel's runfiles, one
 * tree per upstream target, because a package a target does not list cannot be imported there.
 */
function prepareRunfiles(): void {
  rmSync(RUNFILES_DIR, { recursive: true, force: true })
  // For the driver, which gives Oxc the installed packages instead of their typings alone.
  const standardPackages: Record<string, [dir: string, typings: string]> = {}
  const angularPackages: Record<Suite['runfiles'], string[]> = {
    compliance: ['core'],
    ngtsc: ['core', 'forms'],
    typecheck: ['core'],
  }
  for (const [target, packages] of Object.entries(angularPackages)) {
    const root = join(RUNFILES_DIR, target, '_main')
    for (const name of ['typescript', 'rxjs', 'tslib']) {
      const typings = join(root, 'node_modules', name)
      linkTypings(packageDir(name), typings)
      standardPackages[name] = [packageDir(name), typings]
    }
    for (const name of packages) {
      const typings = join(root, 'packages', name, 'npm_package')
      linkTypings(packageDir(`@angular/${name}`), typings)
      standardPackages[`@angular/${name}`] = [packageDir(`@angular/${name}`), typings]
    }
    buildFakeCommon(join(root, 'packages/compiler-cli/src/ngtsc/testing/fake_common/npm_package'))
  }
  writeFileSync(PACKAGES_FILE, JSON.stringify(standardPackages, null, 2))
}

/** Mirrors the directories the suites expect to run in. */
function prepareWorkingDirectories(suites: Suite[]): void {
  rmSync(CWD_DIR, { recursive: true, force: true })
  for (const { cwd } of suites) mkdirSync(join(CWD_DIR, cwd), { recursive: true })
  link(
    join(COMPILER_CLI_DIR, 'test/compliance/test_cases'),
    join(CWD_DIR, 'test/compliance/test_cases'),
  )
}

export async function prepare(suites: Suite[]): Promise<void> {
  if (!existsSync(join(COMPILER_CLI_DIR, 'test/ngtsc/env.ts'))) {
    throw new Error(`${ANGULAR_DIR} is empty. Run: git submodule update --init`)
  }
  prepareRunfiles()
  prepareWorkingDirectories(suites)
  await bundleSpecs(suites)
}
