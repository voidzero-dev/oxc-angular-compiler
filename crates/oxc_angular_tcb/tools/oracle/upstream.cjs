/**
 * Loads the TypeScript sources of the Angular submodule into Node, so that the oracle runs the
 * code the crates port (v22.3.0-next.4) and not the published bundles.
 *
 * Every file is transpiled on its own to CommonJS, with the changes `patch` makes, and cached by
 * content. Packages come from the installed `@angular/compiler-cli` of `e2e/compare`.
 *
 * For another version of Angular, two variables of the environment say where it is:
 * `ANGULAR_PACKAGES` is a directory whose `node_modules` has its packages and its TypeScript, and
 * `ANGULAR_SOURCES` a checkout of its tag, for what runs the sources and specs.
 */
const { createHash } = require('node:crypto')
const fs = require('node:fs')
const Module = require('node:module')
const path = require('node:path')

const REPO = path.resolve(__dirname, '../../../..')
const { ANGULAR_PACKAGES, ANGULAR_SOURCES } = process.env
const PACKAGES = ANGULAR_SOURCES
  ? path.resolve(ANGULAR_SOURCES, 'packages')
  : path.join(REPO, 'crates/oxc_angular_compiler/angular/packages')
const COMPARE = ANGULAR_PACKAGES
  ? path.resolve(ANGULAR_PACKAGES, 'package.json')
  : path.join(REPO, 'napi/angular-compiler/e2e/compare/package.json')

const fromCompare = Module.createRequire(COMPARE)
const ts = fromCompare('typescript')
const compilerCli = fs.realpathSync(
  path.join(path.dirname(COMPARE), 'node_modules/@angular/compiler-cli/package.json'),
)
const fromCompilerCli = Module.createRequire(compilerCli)

/** The first of the files that `file` can stand for in an import. */
function sourceFile(file) {
  const source = file.replace(/\.js$/, '.ts')
  return [source, `${file}.ts`, path.join(file, 'index.ts')].find(
    (candidate) => candidate.endsWith('.ts') && fs.existsSync(candidate),
  )
}

/** A package that only code paths the oracle never takes ask for. */
function absent(name) {
  const missing = () => {
    throw new Error(`${name} is not installed`)
  }
  return new Proxy(missing, { get: (_, key) => (key === '__esModule' ? false : missing) })
}

/**
 * @param {object} options
 * @param {(file: string, text: string) => string} options.patch changes a source file, named by
 *   its path below `packages`
 * @param {string} options.cache a directory for the transpiled files
 * @returns {(file: string) => any} loads a file, named by its path below `packages`
 */
function loadUpstream({ patch, cache }) {
  fs.mkdirSync(cache, { recursive: true })
  if (!fs.existsSync(path.join(PACKAGES, 'compiler/src/compiler.ts'))) {
    throw new Error(`${PACKAGES} is empty. Run: git submodule update --init`)
  }

  const resolveFilename = Module._resolveFilename
  Module._resolveFilename = function (request, parent, ...rest) {
    const isUpstream = parent?.filename?.startsWith(PACKAGES + path.sep)
    if (!isUpstream) return resolveFilename.call(this, request, parent, ...rest)
    const angular = /^@angular\/((?:compiler|compiler-cli)(?:\/.*)?)$/.exec(request)
    if (angular || request.startsWith('.')) {
      const file = angular
        ? path.join(PACKAGES, angular[1])
        : path.resolve(path.dirname(parent.filename), request)
      return sourceFile(file) ?? resolveFilename.call(this, request, parent, ...rest)
    }
    if (request === 'typescript') return fromCompare.resolve('typescript')
    if (Module.isBuiltin(request)) return request
    try {
      return fromCompilerCli.resolve(request)
    } catch {
      const file = path.join(cache, `absent-${request.replaceAll(/\W/g, '_')}.cjs`)
      require.cache[file] = Object.assign(new Module(file), {
        filename: file,
        loaded: true,
        exports: absent(request),
      })
      return file
    }
  }

  require.extensions['.ts'] = function (module, file) {
    const source = fs.readFileSync(file, 'utf8')
    // Sources that also run as ES modules ask for `import.meta.url` there only.
    const text = patch(path.relative(PACKAGES, file), source).replaceAll('import.meta.url', 'null')
    const key = createHash('sha1').update(`${ts.version}\0${file}\0${text}`).digest('hex')
    const cached = path.join(cache, `${key}.js`)
    let output
    if (fs.existsSync(cached)) {
      output = fs.readFileSync(cached, 'utf8')
    } else {
      output = ts.transpileModule(text, {
        fileName: file,
        compilerOptions: {
          target: ts.ScriptTarget.ES2022,
          module: ts.ModuleKind.CommonJS,
          experimentalDecorators: true,
          esModuleInterop: true,
          useDefineForClassFields: false,
          inlineSourceMap: true,
        },
      }).outputText
      fs.writeFileSync(cached, output)
    }
    module._compile(output, file)
  }

  return (file) => require(path.join(PACKAGES, file))
}

module.exports = { COMPARE, PACKAGES, REPO, fromCompare, loadUpstream, ts }
