/**
 * Runs an installed version of Angular on the projects that the specs of another one compile. So a
 * version is asked about what only the specs of a later one show, and the other way around.
 */
const fs = require('node:fs')
const path = require('node:path')
const { pathToFileURL } = require('node:url')

const {
  fromCompare,
  loadUpstream,
  ts,
} = require('../../../oxc_angular_tcb/tools/oracle/upstream.cjs')
const { Describer } = require('./describe.cjs')
const { stagesOf } = require('./reports.cjs')

/** A tree of directories, as a mocked file system starts with. */
function folder(files) {
  const root = {}
  for (const [name, text] of files) {
    const parts = name.split('/').slice(1)
    const file = parts.pop()
    let parent = root
    for (const part of parts) parent = parent[part] ??= {}
    parent[file] = text
  }
  return root
}

/** Parses the files of packages once for all projects. */
function cached(host, parsed) {
  const { getSourceFile } = host
  host.getSourceFile = (name, options, ...rest) => {
    if (!name.startsWith('/node_modules/')) return getSourceFile.call(host, name, options, ...rest)
    const text = host.readFile(name)
    const key = JSON.stringify([name, options, text])
    if (!parsed.has(key)) parsed.set(key, getSourceFile.call(host, name, options, ...rest))
    return parsed.get(key)
  }
  return host
}

/**
 * What `@angular/compiler-cli` reports for the cases of `recording`, with its own typings. Other
 * versions of them are not there: a recording only has what differs from those of its version.
 */
async function replay(recording, typings, cache) {
  const manifest = fromCompare.resolve('@angular/compiler-cli/package.json')
  const ng = await import(pathToFileURL(path.join(path.dirname(manifest), 'bundles/index.js')))
  const { initMockFileSystem } = loadUpstream({ patch: (_file, text) => text, cache })(
    'compiler-cli/src/ngtsc/file_system/testing/index.ts',
  )
  const { cases, texts } = JSON.parse(fs.readFileSync(recording, 'utf8'))
  const describer = new Describer()
  const parsed = new Map()
  const result = []
  for (const { name, directory, files } of cases) {
    if (directory === undefined) continue
    const disk = Object.fromEntries((files ?? []).map(([file, text]) => [file, texts[text]]))
    const system = initMockFileSystem('Unix')
    system.init(folder([...typings, ...Object.entries(disk)]))
    ng.setFileSystem(system)
    const { options, rootNames, errors } = ng.readConfiguration(directory, { noEmit: true })
    const record = { name, directory, disk, stages: null, exitCode: 1, all: [] }
    const found = (diagnostics) => diagnostics.map((it) => describer.diagnostic(it))
    if (errors.length > 0) record.all = found(errors)
    else {
      const host = cached(new ng.NgtscCompilerHost(system, options), parsed)
      const { program, diagnostics } = ng.performCompilation({ rootNames, options, host })
      record.stages = program ? stagesOf(program, describer) : null
      record.exitCode = ng.exitCodeFromResult(diagnostics)
      record.all = found(diagnostics)
    }
    result.push(record)
  }
  return result
}

module.exports = { replay }
