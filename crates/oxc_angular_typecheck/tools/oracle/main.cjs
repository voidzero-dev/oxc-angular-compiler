/**
 * The oracle of the type checker: runs Angular's own compiler (the sources of the submodule) and
 * writes the check files that ngtsc makes, where their code comes from and all errors it reports.
 *
 *     node crates/oxc_angular_typecheck/tools/oracle/main.cjs specs [<name> ...]
 *     node crates/oxc_angular_typecheck/tools/oracle/main.cjs configs
 *     node crates/oxc_angular_typecheck/tools/oracle/main.cjs fixtures
 *     node crates/oxc_angular_typecheck/tools/oracle/main.cjs installed [--out <directory>]
 *     node crates/oxc_angular_typecheck/tools/oracle/main.cjs reports [<name> ...] --out <directory>
 *     node crates/oxc_angular_typecheck/tools/oracle/main.cjs replay <recording> ... --out <directory>
 *     node crates/oxc_angular_typecheck/tools/oracle/main.cjs versions <directory> ...
 *     node crates/oxc_angular_typecheck/tools/oracle/main.cjs project <tsconfig> --out <file> [options]
 *
 * `specs` records Angular's specs as `tests/golden/<name>.json`, `configs` the tsconfigs of
 * `configs.cjs`, and `fixtures` what is reported for the projects in the tests of this crate, of
 * `oxc_angular_project` and `oxc_angular_tcb`. `installed` records those of these
 * projects for which the installed `@angular/compiler-cli` finds something else than the sources of
 * the submodule. `project` records any project, as `ngc --noEmit` sees it.
 *
 * Four of them run any version of Angular, from a directory that has it installed with its
 * TypeScript (`npm install @angular/core@19 @angular/compiler-cli@19 typescript@5.8 ...`).
 * `versions` records what each of the versions in the directories reports for the projects of
 * `versions/cases.cjs`, as `tests/golden/versions.json`. For the others the directory is in the
 * variable `ANGULAR_PACKAGES`: `installed` then records all projects of the tests, and `reports`
 * what Angular's own specs report, for which `ANGULAR_SOURCES` is a checkout of the version.
 * `replay` records what the version reports for the projects in the `reports.json` of others.
 * `tests/reports.rs` compares what they write. Options:
 *
 *     --out <path>  the file, for the others the directory
 *     --lenient     read stylesheets as empty, for projects whose Sass is not compiled
 *     --copy        copy the source into a check file that needs its private classes, and leave the
 *                   source as it is (`InliningMode.CopySourceToTcb`), as this repository does
 *     --stable      order the members of unions as TypeScript 7 does (`stableTypeOrdering`)
 *
 * Needs `pnpm install` and the submodule. The recordings hold the typings of the packages without
 * their comments, and ngtsc read them in that form.
 */
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const { parseArgs } = require('node:util')

const { runSpecs } = require('../../../oxc_angular_tcb/tools/oracle/jasmine.cjs')
const { fromCompare, PACKAGES, ts } = require('../../../oxc_angular_tcb/tools/oracle/upstream.cjs')
const { recordConfigs } = require('./configs.cjs')
const { writeCases, writeTypings } = require('./golden.cjs')
const { recordFixtures, recordInstalled, recordProject } = require('./project.cjs')
const { CaseRecorder } = require('./record.cjs')
const { replay } = require('./replay.cjs')
const { ReportRecorder, version } = require('./reports.cjs')
const { printReports, recordVersions } = require('./versions.cjs')

const CACHE = path.join(
  os.tmpdir(),
  `oxc-angular-typecheck-oracle${process.env.ANGULAR_PACKAGES ? `-${version().angular}` : ''}`,
)
const GOLDEN = path.resolve(__dirname, '../../tests/golden')

const TYPECHECK = 'compiler-cli/src/ngtsc/typecheck'
const NGTSC = 'compiler-cli/test/ngtsc'
const CHECKS = 'extended/test/checks'
const SPECS = {
  diagnostics: [
    `${TYPECHECK}/test/diagnostics_spec.ts`,
    `${TYPECHECK}/test/type_checker_spec.ts`,
    `${TYPECHECK}/test/input_signal_diagnostics_spec.ts`,
    `${TYPECHECK}/test/model_signal_diagnostics_spec.ts`,
    `${TYPECHECK}/test/output_function_diagnostics.spec.ts`,
  ],
  extended: fs
    .readdirSync(path.join(PACKAGES, TYPECHECK, CHECKS))
    .map((name) => `${TYPECHECK}/${CHECKS}/${name}/${name}_spec.ts`),
  template_typecheck: [
    `${NGTSC}/template_typecheck_spec.ts`,
    `${NGTSC}/extended_template_diagnostics_spec.ts`,
  ],
  authoring: [
    `${NGTSC}/authoring_diagnostics_spec.ts`,
    `${NGTSC}/host_bindings_type_check_spec.ts`,
    `${NGTSC}/selectorless_spec.ts`,
    `${NGTSC}/signal_forms_spec.ts`,
  ],
  structure: [
    `${NGTSC}/scope_spec.ts`,
    `${NGTSC}/standalone_spec.ts`,
    `${NGTSC}/host_directives_spec.ts`,
    `${NGTSC}/defer_spec.ts`,
    `${NGTSC}/boundary_spec.ts`,
    `${NGTSC}/imports_spec.ts`,
    `${NGTSC}/service_spec.ts`,
    `${NGTSC}/authoring_inputs_spec.ts`,
    `${NGTSC}/authoring_models_spec.ts`,
    `${NGTSC}/authoring_outputs_spec.ts`,
    `${NGTSC}/authoring_queries_spec.ts`,
  ],
  ngtsc: [`${NGTSC}/ngtsc_spec.ts`],
}
/** Of these, only the files and what is reported are recorded. */
const REPORTS = ['structure', 'ngtsc']
/** The specs that compile projects, which are those that `reports` runs. */
const COMPILING = ['template_typecheck', 'authoring', 'structure', 'ngtsc']
/** Not every check and every version has each of the specs. */
const isThere = (file) => fs.existsSync(path.join(PACKAGES, file))

/** The text of typings without comments, which are most of it. */
function withoutComments(file, text) {
  if (!file.endsWith('.d.ts')) return text
  const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest)
  return ts
    .createPrinter({ removeComments: true, newLine: ts.NewLineKind.LineFeed })
    .printFile(source)
}

/**
 * Puts the typings of the installed packages where the specs look for Bazel's runfiles. Returns
 * them by their names in the file system of the specs.
 */
function prepareRunfiles() {
  const root = path.join(CACHE, 'runfiles')
  fs.rmSync(root, { recursive: true, force: true })
  const main = path.join(root, '_main')
  const typings = new Map()
  const write = (file, name, text) => {
    fs.mkdirSync(path.dirname(file), { recursive: true })
    fs.writeFileSync(file, text)
    typings.set(name, text)
  }
  const copyTypings = (name, to) => {
    const from = fs.realpathSync(path.dirname(fromCompare.resolve(`${name}/package.json`)))
    for (const entry of fs.readdirSync(from, { recursive: true, withFileTypes: true })) {
      const file = path.join(entry.parentPath, entry.name)
      const relative = path.relative(from, file)
      const isTyping = entry.name === 'package.json' || /\.d\.[cm]?ts$/.test(entry.name)
      if (!entry.isFile() || !isTyping || relative.includes('node_modules')) continue
      const text = fs.readFileSync(file, 'utf8')
      write(
        path.join(to, relative),
        `/node_modules/${name}/${relative}`,
        name === 'typescript' ? text : withoutComments(file, text),
      )
    }
  }
  copyTypings('typescript', path.join(main, 'node_modules/typescript'))
  copyTypings('rxjs', path.join(main, 'node_modules/rxjs'))
  copyTypings('@angular/core', path.join(main, 'packages/core/npm_package'))
  copyTypings('@angular/forms', path.join(main, 'packages/forms/npm_package'))
  // Imported by emitted code only.
  fs.mkdirSync(path.join(main, 'node_modules/tslib'), { recursive: true })

  // Upstream's fake `@angular/common`, written as declarations.
  const from = path.join(PACKAGES, 'compiler-cli/src/ngtsc/testing/fake_common')
  const to = path.join(main, 'packages/compiler-cli/src/ngtsc/testing/fake_common/npm_package')
  const entries = ['', 'http'].filter((entry) => fs.existsSync(path.join(from, entry, 'index.ts')))
  for (const entry of entries) {
    const file = path.join(from, entry, 'index.ts')
    const { outputText } = ts.transpileDeclaration(fs.readFileSync(file, 'utf8'), {
      fileName: file,
      compilerOptions: { target: ts.ScriptTarget.ES2022 },
    })
    const name = path.join('/node_modules/@angular/common', entry, 'index.d.ts')
    write(path.join(to, entry, 'index.d.ts'), name, withoutComments('index.d.ts', outputText))
  }
  const manifest = JSON.parse(fs.readFileSync(path.join(from, 'package.json'), 'utf8'))
  const exports = Object.fromEntries(
    entries.map((entry) => {
      const name = path.posix.join('.', entry)
      return [
        name === '.' ? name : `./${name}`,
        { types: `./${path.posix.join(entry, 'index.d.ts')}` },
      ]
    }),
  )
  write(
    path.join(to, 'package.json'),
    '/node_modules/@angular/common/package.json',
    JSON.stringify({ ...manifest, exports }),
  )
  process.env.JS_BINARY__RUNFILES = root
  return typings
}

/** Runs the files of specs, and returns how many specs pass. */
async function runFiles(recorder, files) {
  let passed = 0
  for (const file of files) {
    const spec = path.basename(file).replace(/[._]spec\.ts$/, '')
    const results = await runSpecs(
      () => {
        const { it } = globalThis
        globalThis.it = (title, body) =>
          it(title, async () => {
            await body()
            recorder.finish()
          })
        recorder.load(file)
      },
      (title) => recorder.start(`${spec}: ${title}`),
    )
    passed += results.passed
    for (const { title, error } of results.failed) {
      process.exitCode = 1
      console.error(`FAILED ${spec}: ${String(title)}\n${error.stack}`)
    }
  }
  return passed
}

/** Records what the specs of any version report, in a file, and its typings in another. */
async function recordReports(names, out) {
  const typings = prepareRunfiles()
  const recorder = new ReportRecorder(path.join(CACHE, 'sources'), path.join(CACHE, 'runfiles'))
  const groups = COMPILING.filter((name) => names.length === 0 || names.includes(name))
  const files = groups.flatMap((name) => SPECS[name]).filter(isThere)
  console.log(`${await runFiles(recorder, files)} specs pass`)
  writeCases(path.join(out, 'reports.json'), version(), recorder.cases, typings)
  writeTypings(path.join(out, 'typings.json'), typings)
}

/** Records what an installed version reports for the projects in the recordings of others. */
async function recordReplays(recordings, out) {
  const typings = prepareRunfiles()
  const cases = []
  for (const recording of recordings) {
    cases.push(...(await replay(recording, typings, path.join(CACHE, 'sources'))))
  }
  writeCases(path.join(out, 'reports.json'), version(), cases, typings)
  writeTypings(path.join(out, 'typings.json'), typings)
}

async function recordSpecs(names, out) {
  const typings = prepareRunfiles()
  const recorder = new CaseRecorder(path.join(CACHE, 'sources'))
  for (const [name, specs] of Object.entries(SPECS)) {
    if (names.length > 0 && !names.includes(name)) continue
    const files = specs.filter(isThere)
    recorder.cases = []
    const passed = await runFiles(recorder, files)
    console.log(`${name}: ${passed} specs pass`)
    const cases = REPORTS.includes(name)
      ? recorder.cases.map((record) => ({ ...record, shims: [], sources: [], structural: null }))
      : recorder.cases
    writeCases(path.join(out, `${name}.json`), { source: files }, cases, typings)
  }
  // TypeScript's library is a part of tsrs.
  const read = [...typings].filter(([name]) => !name.startsWith('/node_modules/typescript/'))
  writeTypings(path.join(out, 'typings.json'), new Map(read))
}

const { positionals, values } = parseArgs({
  allowPositionals: true,
  options: {
    out: { type: 'string' },
    lenient: { type: 'boolean', default: false },
    copy: { type: 'boolean', default: false },
    stable: { type: 'boolean', default: false },
  },
})
globalThis.ngDevMode = false
const [command, ...names] = positionals
const directory = path.resolve(values.out ?? GOLDEN)
if (command === 'specs') void recordSpecs(names, directory)
else if (command === 'reports' && values.out !== undefined) void recordReports(names, directory)
else if (command === 'replay' && names.length > 0 && values.out !== undefined)
  void recordReplays(names, directory)
else if (command === 'configs') {
  const cases = recordConfigs(new CaseRecorder(path.join(CACHE, 'sources')))
  writeCases(path.join(directory, 'configs.json'), {}, cases, new Map())
} else if (command === 'fixtures') {
  recordFixtures(
    new CaseRecorder(path.join(CACHE, 'sources')),
    path.join(directory, 'fixtures.json'),
  )
} else if (command === 'installed') {
  const sources = process.env.ANGULAR_PACKAGES ? undefined : path.join(directory, 'fixtures.json')
  void recordInstalled(sources, path.join(directory, 'installed.json'))
} else if (command === 'versions') {
  if (names.length === 0) void printReports()
  else recordVersions(names, path.join(directory, 'versions.json'))
} else if (command === 'project' && names.length === 1 && values.out !== undefined) {
  recordProject(new CaseRecorder(path.join(CACHE, 'sources')), names[0], values)
} else
  throw new Error(
    'Expected `specs`, `configs`, `fixtures`, `installed`, `reports --out <directory>`, `replay <recording> ... --out <directory>`, `versions <directory> ...` or `project <tsconfig> --out <file>`; see main.cjs',
  )
