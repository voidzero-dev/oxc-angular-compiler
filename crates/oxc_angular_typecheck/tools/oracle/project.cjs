/** Records projects on the disk, each as one case without the texts of its files. */
const fs = require('node:fs')
const path = require('node:path')

const { fromCompare, REPO } = require('../../../oxc_angular_tcb/tools/oracle/upstream.cjs')
const { Describer } = require('./describe.cjs')
const { compact, writeCases } = require('./golden.cjs')

/** The directories of the projects of the tests, in `crates`. */
const FIXTURES = [
  'oxc_angular_project/tests/fixtures',
  'oxc_angular_tcb/tests/golden/projects',
  'oxc_angular_typecheck/tests/fixtures',
]

/**
 * Compiles a project as `ngc --noEmit` does. The record has what `ngc` reports, and also what each
 * of its stages finds, since `ngc` stops at the first stage with an error.
 */
function compileProject(recorder, tsconfig, { lenient, copy, stable }) {
  tsconfig = path.resolve(tsconfig)
  recorder.cases = []
  const root = path.dirname(tsconfig)
  recorder.start(path.basename(root))
  recorder.disk = () => ({})

  const ng = recorder.load('compiler-cli/index.ts')
  const compile = recorder.load('compiler-cli/src/perform_compile.ts')
  const { InliningMode } = recorder.load('compiler-cli/src/ngtsc/program_driver/index.ts')
  const { options, rootNames, errors } = ng.readConfiguration(tsconfig, {
    noEmit: true,
    ...(stable && { stableTypeOrdering: true }),
  })
  if (errors.length > 0) throw new Error(compile.formatDiagnostics(errors))
  const host = ng.createCompilerHost({ options })
  host.writeFile = () => {
    throw new Error('Nothing is written')
  }
  if (lenient) {
    host.resourceNameToFileName = (url, from) => path.resolve(path.dirname(from), url)
    host.readResource = (file) => (/\.s?css$/.test(file) ? '' : fs.readFileSync(file, 'utf8'))
  }

  const { program, diagnostics } = compile.performCompilation({
    rootNames,
    options,
    host,
    gatherDiagnostics: (program) => {
      if (copy) program.compiler.programDriver.inliningMode = InliningMode.CopySourceToTcb
      // Checks everything, also if a later stage would not run.
      program.getNgSemanticDiagnostics()
      return compile.defaultGatherDiagnostics(program)
    },
  })
  if (program === undefined) throw new Error(diagnostics.map((d) => d.messageText).join('\n'))
  const stages = {
    options: [...program.getTsOptionDiagnostics(), ...program.getNgOptionDiagnostics()],
    syntactic: program.getTsSyntacticDiagnostics(),
    semantic: program.getTsSemanticDiagnostics(),
    angular: program.getNgSemanticDiagnostics(),
  }
  const [record] = recorder.cases
  record.copies = copy ?? false
  record.stages = Object.fromEntries(
    Object.entries(stages).map(([stage, found]) => [
      stage,
      found.map((diagnostic) => recorder.describer.diagnostic(diagnostic)),
    ]),
  )
  return record
}

/** Records a project with its check files. */
function recordProject(recorder, tsconfig, options) {
  const root = path.dirname(path.resolve(tsconfig))
  const { describer } = recorder
  describer.root = root
  describer.relative = (file) => (file.startsWith(`${root}/`) ? path.relative(root, file) : file)
  const record = compileProject(recorder, tsconfig, options)
  record.shims = record.shims.map(([name, text]) => [describer.relative(name), text])
  for (const [stage, found] of Object.entries(record.stages))
    console.log(`${stage}: ${found.length}`)
  writeCases(path.resolve(options.out), { source: [record.name] }, [record], new Map())
}

/**
 * Records what is reported for the projects of the tests, with the names of files as they are from
 * the root of the repository. Their check files are golden files of `oxc_angular_tcb`.
 */
function recordFixtures(recorder, file) {
  const cases = fixtures().map((directory) => {
    const tsconfig = path.join(REPO, directory, 'tsconfig.json')
    const { name, stages, exitCode, all, output } = compileProject(recorder, tsconfig, {})
    return fixture(directory, { name, stages, exitCode, all, output })
  })
  writeCases(file, {}, cases, new Map())
}

/** The directories of the projects of the tests, from the root of the repository. */
function fixtures() {
  return FIXTURES.flatMap((parent) =>
    fs
      .readdirSync(path.join(REPO, 'crates', parent))
      .sort()
      .map((name) => path.join('crates', parent, name))
      .filter((directory) => fs.existsSync(path.join(REPO, directory, 'tsconfig.json'))),
  )
}

/** The case of a project, with names of files that are the same on each machine. */
function fixture(directory, found) {
  const text = JSON.stringify(found)
    .replaceAll(/(\/|\.\.\/)[\w.@/+-]*\/node_modules\/typescript\/lib\//g, 'lib/')
    .replaceAll(REPO, '')
  return { directory, files: [], shims: [], sources: [], ...JSON.parse(text) }
}

/** Where the messages of a published version lead to: it takes itself for one in development. */
const NEXT_ERRORS = 'https://next.angular.dev/errors'

/**
 * Records what the installed `@angular/compiler-cli` finds in the projects of the tests, where that
 * is not what the sources of the submodule do, whose record is `sources`. Without `sources` it
 * records all of them.
 */
async function recordInstalled(sources, file) {
  const manifest = fromCompare.resolve('@angular/compiler-cli/package.json')
  const { version } = JSON.parse(fs.readFileSync(manifest, 'utf8'))
  const ng = await import(path.join(path.dirname(manifest), 'bundles/index.js'))
  const describer = new Describer()
  const compiler = require(fromCompare.resolve('@angular/compiler/package.json')).version
  const known = new Map()
  for (const record of sources ? JSON.parse(fs.readFileSync(sources, 'utf8')).cases : []) {
    known.set(record.directory, JSON.stringify(record.stages ?? {}))
  }
  const cases = fixtures().map((directory) => {
    const tsconfig = path.join(REPO, directory, 'tsconfig.json')
    const { options, rootNames } = ng.readConfiguration(tsconfig, { noEmit: true })
    const { program } = ng.performCompilation({
      rootNames,
      options,
      gatherDiagnostics: () => [],
    })
    const found = {
      options: [...program.getTsOptionDiagnostics(), ...program.getNgOptionDiagnostics()],
      syntactic: program.getTsSyntacticDiagnostics(),
      semantic: program.getTsSemanticDiagnostics(),
      angular: program.getNgSemanticDiagnostics(),
    }
    const stages = Object.entries(found).map(([stage, found]) => [
      stage,
      found.map((diagnostic) => describer.diagnostic(diagnostic)),
    ])
    const name = path.basename(directory)
    const record = fixture(directory, { name, stages: Object.fromEntries(stages) })
    if (compiler === version) return record
    // The links are other ones than those of a complete installation of the version.
    const [major] = compiler.split('.')
    const text = JSON.stringify(record)
    return JSON.parse(text.replaceAll(`https://v${major}.angular.dev/errors`, NEXT_ERRORS))
  })
  const differs = ({ directory, stages }) =>
    JSON.stringify(compact({ stages }).stages ?? {}) !== known.get(directory)
  writeCases(file, { angular: version }, cases.filter(differs), new Map())
}

module.exports = { recordFixtures, recordInstalled, recordProject }
