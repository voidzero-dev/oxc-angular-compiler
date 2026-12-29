/**
 * Records what the sources of any version of Angular report while its specs run.
 *
 * Unlike `record.cjs`, this knows nothing of ngtsc but `performCompilation`, which is the same in
 * all versions: a case has the files on the disk and what each stage of `ngc` finds.
 */
const path = require('node:path')

const {
  fromCompare,
  loadUpstream,
  ts,
} = require('../../../oxc_angular_tcb/tools/oracle/upstream.cjs')
const { Describer } = require('./describe.cjs')

/** The files that ask for what Bazel builds, or for Angular's own Rust preprocessor. */
function patch(runfiles) {
  const helpers = `
    const main = ${JSON.stringify(path.join(runfiles, '_main'))};
    export function getAngularPackagesFromRunfiles() {
      return [{name: 'core', pkgPath: main + '/packages/core/npm_package/'}];
    }
    export function resolveFromRunfiles(file: string) {
      return main + '/' + file.replace(/^(_main|angular|npm)\\//, '');
    }`
  return (file, text) => {
    switch (file) {
      case 'compiler-cli/src/ngtsc/testing/src/runfile_helpers.ts':
        return helpers
      case 'compiler-cli/src/ngtsc/testing/src/ngp_test_driver.ts':
        return 'export const isNgpTestMode = () => false;'
      case 'compiler-cli/src/ngtsc/testing/src/ngp_emit_normalizer.ts':
        return 'export {}'
    }
    return text
  }
}

/** What each stage of `ngc` finds, also if a stage before it has errors. */
function stagesOf(program, describer) {
  const stages = {
    options: () => [...program.getTsOptionDiagnostics(), ...program.getNgOptionDiagnostics()],
    syntactic: () => program.getTsSyntacticDiagnostics(),
    semantic: () => program.getTsSemanticDiagnostics(),
    angular: () => program.getNgSemanticDiagnostics(),
  }
  return Object.fromEntries(
    Object.entries(stages).map(([stage, find]) => {
      try {
        return [stage, find().map((diagnostic) => describer.diagnostic(diagnostic))]
      } catch (error) {
        return [stage, [{ code: 500, category: 'Error', message: error.message }]]
      }
    }),
  )
}

class ReportRecorder {
  constructor(cache, runfiles) {
    this.load = loadUpstream({ patch: patch(runfiles), cache })
    this.describer = new Describer()
    this.cases = []
    const compile = this.load('compiler-cli/src/perform_compile.ts')
    const { performCompilation } = compile
    compile.performCompilation = (args) => {
      const disk = this.disk()
      const result = performCompilation(args)
      this.cases.push({
        name: this.title,
        directory: args.options.basePath,
        disk,
        stages: result.program ? stagesOf(result.program, this.describer) : null,
        exitCode: compile.exitCodeFromResult(result.diagnostics),
        all: result.diagnostics.map((diagnostic) => this.describer.diagnostic(diagnostic)),
      })
      return result
    }
    this.files = this.load('compiler-cli/src/ngtsc/file_system/index.ts')
  }

  start(title) {
    this.title = title
  }

  finish() {}

  /** The files that the running spec has written, without what it has emitted. */
  disk() {
    const files = {}
    const visit = (dir, folder) => {
      for (const [name, entry] of Object.entries(folder)) {
        const file = dir + name
        if (typeof entry === 'string') files[file] = entry
        else if (!(entry instanceof Uint8Array) && file !== '/built') visit(`${file}/`, entry)
      }
    }
    const root = this.files.getFileSystem().dump()
    visit('/', root['/'] ?? root)
    return files
  }
}

/** The versions of the packages that run. */
function version() {
  const manifest = fromCompare.resolve('@angular/compiler-cli/package.json')
  return { angular: require(manifest).version, typescript: ts.version }
}

module.exports = { ReportRecorder, stagesOf, version }
