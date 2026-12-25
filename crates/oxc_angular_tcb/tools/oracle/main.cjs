/**
 * The oracle of the type-check block port: runs Angular's own compiler (the sources of the
 * submodule) and writes what its target binder and its block generator get and return as golden
 * files.
 *
 *     node crates/oxc_angular_tcb/tools/oracle/main.cjs specs
 *     node crates/oxc_angular_tcb/tools/oracle/main.cjs hosts
 *     node crates/oxc_angular_tcb/tools/oracle/main.cjs project <tsconfig> [options]
 *     node crates/oxc_angular_tcb/tools/oracle/main.cjs contexts specs
 *     node crates/oxc_angular_tcb/tools/oracle/main.cjs contexts project <tsconfig> [options]
 *
 * `specs` records Angular's specs of the binder and of template type checking. `hosts` records the
 * nodes that host bindings are made to. `project` compiles a project as `ngc --noEmit` does and
 * records its components. With `contexts` before them, `specs` and `project` record whole check
 * files in place of single blocks, for `tests/contexts`. Options:
 *
 *     --out <dir>    write `<dir>/binder/<name>.json` and `<dir>/tcb/<name>.json`, not the golden
 *                    files of the two crates. Set `ORACLE_GOLDEN=<dir>` to run the Rust tests on
 *                    them
 *     --name <name>  the name of the project's files; by default that of its directory
 *     --root <dir>   what the names of files are relative to, if not the directory of the tsconfig
 *     --sample <KiB> keep cases of about this size in each file, with as many different statements
 *                    as possible
 *     --lenient      read stylesheets as empty, for projects whose Sass is not compiled
 *     --copy         with `contexts`: copy a source into its check file where ngtsc would edit it
 *                    (`InliningMode.CopySourceToTcb`), and write the cases that do so
 *     --shims <file> compare the generated shims with those of another ngtsc: a JSON object of
 *                    file names and texts
 *
 * The golden files `basic`, `gen400` and `components` are of projects outside the repository: three
 * components, 400 generated ones and those of Angular Material with their examples. The last two
 * are made with `--lenient --sample 120`.
 *
 * Those named `expressions`, `cases`, `recovery` and `selectorless`, with a `_loose` or `_basic`,
 * are of the configurations of `tests/golden/project`, copied from the directories of `--out`. The
 * binder has those that are not of the same templates as another:
 *
 *     node crates/oxc_angular_tcb/tools/oracle/main.cjs project \
 *       crates/oxc_angular_tcb/tests/golden/project/tsconfig.json --out <dir> --name expressions
 *     node crates/oxc_angular_tcb/tools/oracle/main.cjs project \
 *       crates/oxc_angular_tcb/tests/golden/project/tsconfig.cases.json --out <dir> --name cases
 *
 * The golden files of whole check files are made with
 *
 *     node crates/oxc_angular_tcb/tools/oracle/main.cjs contexts specs --sample 100
 *     node crates/oxc_angular_tcb/tools/oracle/main.cjs contexts specs --sample 40 --copy
 *     node crates/oxc_angular_tcb/tools/oracle/main.cjs contexts project \
 *       crates/oxc_angular_project/tests/fixtures/<project>/tsconfig.json \
 *       --root crates/oxc_angular_project/tests/fixtures --name project_<project>
 *
 * and the last one again with `--copy`, for each project in `fixtures`.
 *
 * Needs `pnpm install` and the submodule. A file name in a recording is relative to the project, and
 * for a package it starts at the last `node_modules`.
 */
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const { parseArgs } = require('node:util')

const { recordContexts } = require('./contexts.cjs')
const { writeBindings, writeBlocks, writeContexts, writeHosts } = require('./golden.cjs')
const { recordHosts } = require('./hosts.cjs')
const { runSpecs } = require('./jasmine.cjs')
const { Recorder } = require('./record.cjs')
const { fromCompare, REPO, ts } = require('./upstream.cjs')

const CACHE = path.join(os.tmpdir(), 'oxc-angular-tcb-oracle')

const TYPECHECK = 'compiler-cli/src/ngtsc/typecheck/test'
const NGTSC = 'compiler-cli/test/ngtsc'
const SPECS = {
  binding: ['compiler/test/render3/view/binding_spec.ts'],
  type_check_block: [`${TYPECHECK}/type_check_block_spec.ts`],
  signals: [
    `${TYPECHECK}/input_signal_diagnostics_spec.ts`,
    `${TYPECHECK}/model_signal_diagnostics_spec.ts`,
    `${NGTSC}/authoring_inputs_spec.ts`,
    `${NGTSC}/authoring_models_spec.ts`,
    `${NGTSC}/signal_forms_spec.ts`,
  ],
  host_bindings: [`${NGTSC}/host_bindings_type_check_spec.ts`],
  diagnostics: [
    `${TYPECHECK}/diagnostics_spec.ts`,
    `${TYPECHECK}/output_function_diagnostics.spec.ts`,
    `${TYPECHECK}/span_comments_spec.ts`,
    `${TYPECHECK}/type_checker__get_symbol_of_template_node_spec.ts`,
    `${NGTSC}/boundary_spec.ts`,
    `${NGTSC}/defer_spec.ts`,
    `${NGTSC}/host_directives_spec.ts`,
    `${NGTSC}/selectorless_spec.ts`,
    `${NGTSC}/template_typecheck_spec.ts`,
  ],
}

/** The specs whose check files are recorded. */
const CONTEXTS = {
  type_check_block: [`${TYPECHECK}/type_check_block_spec.ts`],
  type_constructor: [
    `${TYPECHECK}/type_constructor_spec.ts`,
    `${TYPECHECK}/type_parameter_emitter_spec.ts`,
    `${TYPECHECK}/program_spec.ts`,
    `${TYPECHECK}/type_checker_spec.ts`,
  ],
  signals: SPECS.signals,
  host_bindings: SPECS.host_bindings,
  diagnostics: SPECS.diagnostics,
}

/** Links the typings of the installed packages where the specs look for Bazel's runfiles. */
function prepareRunfiles() {
  const root = path.join(CACHE, 'runfiles')
  fs.rmSync(root, { recursive: true, force: true })
  const linkTypings = (name, to) => {
    const visit = (from, dir) => {
      for (const entry of fs.readdirSync(from, { withFileTypes: true })) {
        const file = path.join(from, entry.name)
        if (entry.isDirectory()) {
          if (entry.name !== 'node_modules') visit(file, path.join(dir, entry.name))
        } else if (entry.name === 'package.json' || /\.d\.[cm]?ts$/.test(entry.name)) {
          fs.mkdirSync(dir, { recursive: true })
          fs.symlinkSync(file, path.join(dir, entry.name))
        }
      }
    }
    visit(fs.realpathSync(path.dirname(fromCompare.resolve(`${name}/package.json`))), to)
  }
  const main = path.join(root, '_main')
  linkTypings('typescript', path.join(main, 'node_modules/typescript'))
  linkTypings('rxjs', path.join(main, 'node_modules/rxjs'))
  linkTypings('@angular/core', path.join(main, 'packages/core/npm_package'))
  linkTypings('@angular/forms', path.join(main, 'packages/forms/npm_package'))
  // Imported by emitted code only.
  fs.mkdirSync(path.join(main, 'node_modules/tslib'), { recursive: true })

  // Upstream's fake `@angular/common`, written as declarations.
  const sources = path.join(REPO, 'crates/oxc_angular_compiler/angular/packages/compiler-cli')
  const from = path.join(sources, 'src/ngtsc/testing/fake_common')
  const to = path.join(main, 'packages/compiler-cli/src/ngtsc/testing/fake_common/npm_package')
  for (const entry of ['', 'http']) {
    const file = path.join(from, entry, 'index.ts')
    const { outputText } = ts.transpileDeclaration(fs.readFileSync(file, 'utf8'), {
      fileName: file,
      compilerOptions: { target: ts.ScriptTarget.ES2022 },
    })
    fs.mkdirSync(path.join(to, entry), { recursive: true })
    fs.writeFileSync(path.join(to, entry, 'index.d.ts'), outputText)
  }
  const manifest = JSON.parse(fs.readFileSync(path.join(from, 'package.json'), 'utf8'))
  const exports = Object.fromEntries(
    ['', '/http'].map((dir) => [`.${dir}`, { types: `.${dir}/index.d.ts` }]),
  )
  fs.writeFileSync(path.join(to, 'package.json'), JSON.stringify({ ...manifest, exports }))
  process.env.JS_BINARY__RUNFILES = root
}

function writeGolden(recorder, name, header, out, options) {
  if (recorder.contexts?.length === 0) return
  if (recorder.contexts !== undefined) {
    const file =
      out === undefined
        ? path.join(REPO, `crates/oxc_angular_tcb/tests/golden/contexts/${name}.json`)
        : path.resolve(out, 'contexts', `${name}.json`)
    return writeContexts(file, header, recorder.contexts, options)
  }
  const file = (crate) =>
    out === undefined
      ? path.join(REPO, `crates/oxc_angular_${crate}/tests/golden/${name}.json`)
      : path.resolve(out, crate, `${name}.json`)
  writeBindings(file('binder'), header, recorder.bindings, options)
  if (recorder.blocks.length > 0) writeBlocks(file('tcb'), header, recorder.blocks, options)
}

function newRecorder({ contexts, copy }) {
  const recorder = new Recorder(path.join(CACHE, 'sources'))
  if (contexts) recordContexts(recorder, { copy })
  return recorder
}

async function recordSpecs({ contexts, out, sample, copy }) {
  prepareRunfiles()
  const recorder = newRecorder({ contexts, copy })
  for (const [name, files] of Object.entries(contexts ? CONTEXTS : SPECS)) {
    recorder.bindings = []
    recorder.blocks = []
    if (contexts) recorder.contexts = []
    let passed = 0
    for (const file of files) {
      const spec = path.basename(file).replace(/[._]spec\.ts$/, '')
      const results = await runSpecs(
        () => recorder.load(file),
        (title) => (recorder.context = `${spec}: ${title}`),
      )
      passed += results.passed
      for (const { title, error } of results.failed) {
        // The specs expect the texts of the mode that they have chosen.
        if (copy) continue
        process.exitCode = 1
        console.error(`FAILED ${spec}: ${String(title)}\n${String(error.stack)}`)
      }
    }
    console.log(`${name}: ${passed} specs pass`)
    const options = { tree: true, sample: Number(sample ?? 0) }
    writeGolden(recorder, copy ? `${name}--copy` : name, { source: files }, out, options)
  }
}

function recordProject(tsconfig, { name, root, out, sample, lenient, shims, contexts, copy }) {
  tsconfig = path.resolve(tsconfig)
  name ??= path.basename(path.dirname(tsconfig))
  if (copy) name += '--copy'
  root = path.resolve(root ?? path.dirname(tsconfig))
  const recorder = newRecorder({ contexts, copy })
  const ng = recorder.load('compiler-cli/index.ts')
  recorder.relative = (text) =>
    text.replace(/^.*\/node_modules\//, 'node_modules/').replace(`${root}/`, '')
  recorder.relativeText = (text) =>
    text.replaceAll(/\S*\/node_modules\//g, 'node_modules/').replaceAll(`${root}/`, '')

  const { options, rootNames, errors } = ng.readConfiguration(tsconfig)
  if (errors.length > 0) throw new Error(ts.formatDiagnostics(errors, ts.createCompilerHost({})))
  const host = ng.createCompilerHost({ options })
  if (lenient) {
    host.resourceNameToFileName = (url, from) => path.resolve(path.dirname(from), url)
    host.readResource = (file) => (/\.s?css$/.test(file) ? '' : fs.readFileSync(file, 'utf8'))
  }
  const handlers = recorder.load('compiler-cli/src/ngtsc/typecheck/src/context.ts')
  const { addDirective } = handlers.TypeCheckContextImpl.prototype
  handlers.TypeCheckContextImpl.prototype.addDirective = function (ref, ...rest) {
    recorder.context = `${path.relative(root, ref.node.getSourceFile().fileName)}: ${ref.node.name.text}`
    return addDirective.call(this, ref, ...rest)
  }
  const program = new ng.NgtscProgram(rootNames, options, host)
  const sources = program
    .getTsProgram()
    .getSourceFiles()
    .filter(
      ({ isDeclarationFile, fileName }) => !isDeclarationFile && !/\.ng\w+\.ts$/.test(fileName),
    )
    .map(({ fileName }) => recorder.relative(fileName))
  const diagnostics = [
    ...program.getNgOptionDiagnostics(),
    ...program.getNgStructuralDiagnostics(),
    ...program.getNgSemanticDiagnostics(),
  ]
  console.log(`${recorder.blocks.length} blocks, ${diagnostics.length} diagnostics`)

  if (shims !== undefined) {
    const others = JSON.parse(fs.readFileSync(shims, 'utf8'))
    const ours = new Map(
      program.compiler.programDriver
        .getProgram()
        .getSourceFiles()
        .map((file) => [file.fileName, file.text]),
    )
    const different = Object.keys(others).filter((file) => others[file] !== ours.get(file))
    console.log(
      `${Object.keys(others).length - different.length} of ${Object.keys(others).length} shims identical`,
    )
    for (const file of different.slice(0, 10)) {
      const [theirs, own] = [others[file], ours.get(file) ?? ''].map((text) => text.split('\n'))
      const line = theirs.findIndex((text, index) => text !== own[index])
      console.log(`${path.relative(root, file)}:${line + 1}\n- ${theirs[line]}\n+ ${own[line]}`)
    }
    if (different.length > 0) process.exitCode = 1
  }
  const header = { source: [name], ...(contexts && { sources }) }
  writeGolden(recorder, name, header, out, {
    sample: Number(sample ?? 0),
    tree: out !== undefined,
  })
}

const { positionals, values } = parseArgs({
  allowPositionals: true,
  options: {
    out: { type: 'string' },
    name: { type: 'string' },
    root: { type: 'string' },
    sample: { type: 'string' },
    lenient: { type: 'boolean', default: false },
    copy: { type: 'boolean', default: false },
    shims: { type: 'string' },
  },
})
globalThis.ngDevMode = false
const contexts = positionals[0] === 'contexts'
if (contexts) positionals.shift()
if (positionals[0] === 'specs') void recordSpecs({ ...values, contexts })
else if (positionals[0] === 'hosts') {
  writeHosts(
    path.join(REPO, 'crates/oxc_angular_tcb/tests/golden/upstream/hosts.json'),
    recordHosts(new Recorder(path.join(CACHE, 'sources'))),
  )
} else if (positionals[0] === 'project' && positionals[1]) {
  recordProject(positionals[1], { ...values, contexts })
} else
  throw new Error('Expected `specs`, `hosts` or `project <tsconfig>`; see the head of main.cjs')
