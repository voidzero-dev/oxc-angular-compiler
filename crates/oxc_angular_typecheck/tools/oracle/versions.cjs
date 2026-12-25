/**
 * Records what `ngc --noEmit` of published versions of Angular reports for small projects that use
 * what has changed between them. Each version runs with its own TypeScript.
 */
const { execFileSync } = require('node:child_process')
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const { pathToFileURL } = require('node:url')

const { compact } = require('./golden.cjs')

const FILES = {
  ...require('./versions/library.cjs'),
}
const CASES = require('./versions/cases.cjs')

const COMPILER_OPTIONS = {
  target: 'es2022',
  module: 'es2022',
  moduleResolution: 'bundler',
  strict: true,
  noLib: true,
  experimentalDecorators: true,
  types: [],
}

/** Where the tsconfig of a case is, if it does not say it. */
const PROJECT = 'tsconfig.json'

/**
 * The tsconfig of a case. An option that is `undefined` is not set. All its sources are root files,
 * unless it says itself which are, with `files` or `include`.
 */
function tsconfig({ files, options = {}, project = PROJECT, roots }) {
  const { compilerOptions, angularCompilerOptions } = options
  const sources = ['lib.d.ts', ...Object.keys(files).filter((name) => /\.[mc]?ts$/.test(name))]
  return JSON.stringify({
    compilerOptions: { ...COMPILER_OPTIONS, ...compilerOptions },
    angularCompilerOptions: { strictTemplates: true, ...angularCompilerOptions },
    ...(roots ?? {
      files: sources.map((name) => path.posix.relative(path.posix.dirname(project), name)),
    }),
  })
}

/** Writes a case to a directory. */
function writeCase(test, directory) {
  const all = { ...FILES, ...test.files, [test.project ?? PROJECT]: tsconfig(test) }
  for (const [name, text] of Object.entries(all)) {
    const file = path.join(directory, name)
    fs.mkdirSync(path.dirname(file), { recursive: true })
    fs.writeFileSync(file, text)
  }
}

/**
 * Prints what the packages of `ANGULAR_PACKAGES` report for each case, or `null` if they crash. For
 * a case with `isPrinted`, what `ngc` prints comes last.
 */
async function printReports() {
  const { fromCompare, ts } = require('../../../oxc_angular_tcb/tools/oracle/upstream.cjs')
  const { Describer } = require('./describe.cjs')
  const manifest = fromCompare.resolve('@angular/compiler-cli/package.json')
  const ng = await import(pathToFileURL(path.join(path.dirname(manifest), 'bundles/index.js')))
  const reports = CASES.map((test) => {
    const directory = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'oxc-versions-')))
    const describer = new Describer(
      (file) => `/${path.relative(directory, file).replaceAll('\\', '/')}`,
    )
    describer.root = directory
    describer.prefix = '/'
    try {
      writeCase(test, directory)
      const project = path.join(directory, test.project ?? PROJECT)
      const config = ng.readConfiguration(project, { noEmit: true })
      const { diagnostics } = config.errors.length > 0 ? config : ng.performCompilation(config)
      const all = config.errors.length > 0 ? config.errors : diagnostics
      if (all.some(({ code }) => code === ng.UNKNOWN_ERROR_CODE)) return null
      const found = all.map((diagnostic) => compact(describer.diagnostic(diagnostic)))
      if (test.isPrinted) {
        found.push(
          ng.formatDiagnostics(all, {
            getCurrentDirectory: () => directory,
            getCanonicalFileName: (file) => file,
            getNewLine: () => '\n',
          }),
        )
      }
      return found
    } finally {
      fs.rmSync(directory, { recursive: true, force: true })
    }
  })
  process.stdout.write(
    JSON.stringify({ angular: require(manifest).version, typescript: ts.version, reports }),
  )
}

/** JSON with the texts of files and each diagnostic on a line. */
function print(golden) {
  const list = (values, indent) =>
    values.length === 0
      ? '[]'
      : `[\n${values.map((value) => indent + value).join(',\n')}\n${indent.slice(1)}]`
  const table = (values, indent) =>
    `{\n${Object.entries(values)
      .map(([key, value]) => `${indent}${JSON.stringify(key)}: ${value}`)
      .join(',\n')}\n${indent.slice(1)}}`
  const texts = (files, indent) =>
    list(
      Object.entries(files).map((file) => JSON.stringify(file)),
      indent,
    )
  const cases = golden.cases.map((test) => {
    const { name, changes, project, hasTypeScript, isPrinted, tsconfig, files, reports } = test
    return table(
      {
        name: JSON.stringify(name),
        changes: JSON.stringify(changes),
        ...(project && { project: JSON.stringify(project) }),
        ...(hasTypeScript && { hasTypeScript }),
        ...(isPrinted && { isPrinted }),
        tsconfig: JSON.stringify(tsconfig),
        files: texts(files, '   '),
        reports: list(
          reports.map(({ from, to, diagnostics }) =>
            table(
              {
                from: JSON.stringify(from),
                to: JSON.stringify(to),
                diagnostics:
                  diagnostics &&
                  list(
                    diagnostics.map((it) => JSON.stringify(it)),
                    '      ',
                  ),
              },
              '     ',
            ),
          ),
          '    ',
        ),
      },
      '  ',
    )
  })
  return `${table(
    {
      versions: list(
        golden.versions.map((version) => JSON.stringify(version)),
        '  ',
      ),
      library: texts(golden.library, '  '),
      cases: list(cases, ' '),
    },
    ' ',
  )}\n`
}

/** The packages of each directory report on each case; the same reports are written once. */
function recordVersions(directories, file) {
  const found = directories.map((directory) => {
    const main = path.join(__dirname, 'main.cjs')
    const env = { ...process.env, ANGULAR_PACKAGES: directory }
    const output = execFileSync(process.execPath, [main, 'versions'], {
      env,
      maxBuffer: 2 ** 28,
      stdio: ['ignore', 'pipe', 'inherit'],
    })
    return JSON.parse(output.toString())
  })
  const cases = CASES.map((test, index) => {
    const reports = []
    for (const { angular, reports: all } of found) {
      const text = JSON.stringify(all[index])
      const last = reports.at(-1)
      if (last !== undefined && JSON.stringify(last.diagnostics) === text) last.to = angular
      else reports.push({ from: angular, to: angular, diagnostics: all[index] })
    }
    return { ...test, tsconfig: tsconfig(test), reports }
  })
  const versions = found.map(({ angular, typescript }) => [angular, typescript])
  fs.writeFileSync(file, print({ versions, library: FILES, cases }))
}

module.exports = { printReports, recordVersions }
