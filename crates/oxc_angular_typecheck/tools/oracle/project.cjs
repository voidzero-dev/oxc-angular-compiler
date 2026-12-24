/** Records projects on the disk, each as one case without the texts of its files. */
const fs = require('node:fs')
const path = require('node:path')

const { REPO } = require('../../../oxc_angular_tcb/tools/oracle/upstream.cjs')
const { writeCases } = require('./golden.cjs')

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
  const directories = FIXTURES.flatMap((parent) =>
    fs
      .readdirSync(path.join(REPO, 'crates', parent))
      .sort()
      .map((name) => path.join('crates', parent, name))
      .filter((directory) => fs.existsSync(path.join(REPO, directory, 'tsconfig.json'))),
  )
  const cases = directories.map((directory) => {
    const tsconfig = path.join(REPO, directory, 'tsconfig.json')
    const { name, stages, exitCode, all, output } = compileProject(recorder, tsconfig, {})
    const found = JSON.stringify({ stages, exitCode, all, output })
      .replaceAll(/(\/|\.\.\/)[\w.@/+-]*\/node_modules\/typescript\/lib\//g, 'lib/')
      .replaceAll(REPO, '')
    return { name, directory, files: [], shims: [], sources: [], ...JSON.parse(found) }
  })
  writeCases(file, {}, cases, new Map())
}

module.exports = { recordFixtures, recordProject }
