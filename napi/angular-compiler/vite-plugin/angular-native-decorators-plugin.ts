import { dirname } from 'node:path'

import type TS from 'typescript'
import { transformWithOxc, type Plugin, type ResolvedConfig, type Rolldown } from 'vite'

import { projectTypescript } from './utils/tsconfig.js'

// The words that a decorator can follow: `export default @dec class {}`, and the ones before an
// expression, such as `@dec class {}`. After any other word, `@` is in a string (`user@host`).
const KEYWORDS =
  'await|case|default|delete|export|extends|in|instanceof|new|of|return|throw|typeof|void|yield'
// The token before a decorator: none, one of these, or punctuation. A string is none (`'@a/b'`), as
// is the start of a comment (`/*@__PURE__*/`).
const BEFORE_DECORATOR = `(?:^|[^\\w$*'"\`]|[^/*]\\*|\\b(?:${KEYWORDS}))`
// `@` where a decorator can start. JSDoc tags match, too: see `mayHaveDecorator`. Rolldown runs it
// on all TypeScript files.
const DECORATOR_REGEX = new RegExp(`${BEFORE_DECORATOR}@[^'"\`]`, 'm')
const DECORATOR_START_REGEX = new RegExp(`@(?<=${BEFORE_DECORATOR}@)`, 'g')
// Its name (or the parenthesis of `@(a.b)`, or an escape), and what is after it. Not `@ts-ignore` or
// `@angular/core`, nor the blocks of a template, which are reserved words.
const DECORATOR_NAME_REGEX =
  /(?:\s|\/\*[^]*?\*\/|\/\/.*)*(?!(?:if|else|for|switch|case|default|import)\b)([\p{ID_Start}$_][\p{ID_Continue}$]*(?![\p{ID_Continue}$-]|\/[^*/])|[(\\])/uy
const ANGULAR_IMPORT_REGEX = /\bimport\s*\{([^}]*)\}\s*from\s*['"]@angular\/core['"]/g

/** How TypeScript is stripped from a file. */
interface FileOptions {
  /** Whether its decorators are those of `experimentalDecorators`. */
  experimentalDecorators: boolean
  /** Whether its class fields stay class fields. */
  useDefineForClassFields: boolean
  /** The tsconfig these come from. Unset without one. */
  tsconfig?: string
}

type StripOptions = Pick<Rolldown.TransformOptions, 'decorator'> & {
  tsconfig?: boolean | string
}

/**
 * The decorators that TypeScript has to lower: those of JavaScript, which a file has without
 * `experimentalDecorators`. ngtsc leaves all but Angular's own to TypeScript, and so does the
 * compiler. But neither Vite nor Rolldown lowers them, and no browser can parse one.
 */
export class NativeDecorators {
  #config: ResolvedConfig | undefined
  /** How Rolldown strips TypeScript, outside Vite. */
  #rolldownOptions: StripOptions = {}

  setConfig(config: ResolvedConfig): void {
    this.#config = config
  }

  setRolldownOptions({ tsconfig, transform }: Rolldown.InputOptions): void {
    this.#rolldownOptions = { tsconfig: tsconfig ?? true, decorator: transform?.decorator }
  }

  /** Whether something else strips TypeScript, which may lower them. */
  get isDisabled(): boolean {
    return this.#config?.oxc === false
  }

  /**
   * How TypeScript will be stripped from the file `id`. Its tsconfig is the one that Vite or
   * Rolldown finds for it, so this asks by a transform of a few characters.
   */
  async optionsOf(id: string): Promise<FileOptions> {
    const config = this.#config
    // Vite takes its own option `tsconfig` from `config`, if it has it: before 8.3 it strips
    // TypeScript with the nearest `tsconfig.json`, and before 8.2 it fails with a path here.
    const { decorator, tsconfig }: StripOptions = config
      ? { decorator: (config.oxc || undefined)?.decorator }
      : this.#rolldownOptions
    const result = await transformWithOxc(
      '@d class A { f = 1 }',
      id,
      { tsconfig, ...(decorator && { decorator }) },
      undefined,
      config,
    )
    return {
      experimentalDecorators: !result.code.includes('@d'),
      useDefineForClassFields: !result.code.includes('this.f'),
      tsconfig: result.tsconfigFilePaths[0],
    }
  }
}

/**
 * Whether `code` may have a decorator, other than those it imports from `@angular/core` if
 * `ignoreAngular` is set. Most `@` in comments are left out.
 */
export function mayHaveDecorator(code: string, ignoreAngular = false): boolean {
  let angularNames: Set<string> | undefined
  for (const { index: at } of code.matchAll(DECORATOR_START_REGEX)) {
    DECORATOR_NAME_REGEX.lastIndex = at + 1
    const name = DECORATOR_NAME_REGEX.exec(code)?.[1]
    if (name === undefined) continue
    const line = code.slice(at === 0 ? 0 : code.lastIndexOf('\n', at - 1) + 1, at)
    if (/^\s*\/\//.test(line)) continue
    // A line in a comment starts like a multiplication.
    if (/^\s*\/?\*/.test(line) && code.lastIndexOf('/*', at) > code.lastIndexOf('*/', at)) {
      continue
    }
    if (!ignoreAngular) return true
    angularNames ??= new Set(
      [...code.matchAll(ANGULAR_IMPORT_REGEX)].flatMap(([, names]) =>
        names.split(',').map((name) =>
          name
            .split(/\sas\s/)
            .at(-1)!
            .trim(),
        ),
      ),
    )
    if (!angularNames.has(name)) return true
  }
  return false
}

/**
 * Lowers the decorators of JavaScript that the compiler has left, with the TypeScript of the
 * project, as ngtsc does: in the output of the compiler, and in files it has nothing to do with.
 *
 * TypeScript is loaded for the first such file only.
 */
export function nativeDecoratorsPlugin(
  decorators: NativeDecorators,
  { include, exclude }: { include: RegExp; exclude: RegExp[] },
): Plugin {
  let compilerOptions = new Map<string, TS.CompilerOptions>()

  /** The options of the tsconfig `path` which matter for the emit of one file. */
  function compilerOptionsOf(ts: typeof TS, path: string): TS.CompilerOptions {
    let options = compilerOptions.get(path)
    if (!options) {
      const { config } = ts.readConfigFile(path, (file) => ts.sys.readFile(file))
      // Its `files` are of no interest.
      const host = { ...ts.sys, readDirectory: () => [] }
      const parsed = ts.parseJsonConfigFileContent(config ?? {}, host, dirname(path), {}, path)
      const { importHelpers, verbatimModuleSyntax } = parsed.options
      options = { importHelpers, verbatimModuleSyntax }
      compilerOptions.set(path, options)
    }
    return options
  }

  return {
    name: '@oxc-angular/vite-native-decorators',
    configResolved(config) {
      decorators.setConfig(config)
    },
    options(options) {
      decorators.setRolldownOptions(options)
    },
    buildStart() {
      compilerOptions = new Map()
    },
    watchChange(id) {
      if (id.endsWith('.json')) compilerOptions.clear()
    },
    transform: {
      // After the compiler.
      order: 'pre',
      filter: { id: { include, exclude }, code: DECORATOR_REGEX },
      async handler(code, id) {
        const file = id.replace(/[?#].*$/, '')
        if (decorators.isDisabled || !mayHaveDecorator(code)) return
        const { experimentalDecorators, useDefineForClassFields, tsconfig } =
          await decorators.optionsOf(file)
        if (experimentalDecorators) return

        const found = findDecorators(
          this.parse(code, { lang: file.endsWith('x') ? 'tsx' : 'ts', astType: 'ts' }),
        )
        if (found.length === 0) return
        const textOf = ({ start, end }: Node) => code.slice(start, end).split('(')[0]
        const setting = `"experimentalDecorators": true in ${tsconfig ?? 'a tsconfig.json'}`
        const parameter = found.find(({ isParameter }) => isParameter)
        if (parameter) {
          // TypeScript would leave it out without a word when it sees one file only.
          this.error(
            `${textOf(parameter.node)} decorates a parameter, which JavaScript has no ` +
              `decorators for (TS1206). Set ${setting}.`,
          )
        }
        const ts = projectTypescript(file)
        if (!ts) {
          this.error(
            `${textOf(found[0].node)} is a decorator of JavaScript, because ` +
              `\`experimentalDecorators\` is not set. As in the Angular CLI, TypeScript has to ` +
              `transform it, which no browser supports, and the package \`typescript\` is not ` +
              `installed. Install it, or, if the decorator is one for that option, set ${setting}.`,
          )
        }

        const { outputText, sourceMapText } = ts.transpileModule(code, {
          fileName: file,
          compilerOptions: {
            ...(tsconfig !== undefined && compilerOptionsOf(ts, tsconfig)),
            useDefineForClassFields,
            experimentalDecorators: false,
            // The first target that the Angular CLI uses. Only `ESNext` keeps decorators.
            target: ts.ScriptTarget.ES2022,
            module: ts.ModuleKind.ESNext,
            jsx: ts.JsxEmit.Preserve,
            newLine: ts.NewLineKind.LineFeed,
            sourceMap: true,
          },
        })
        return {
          code: outputText.replace(/\n\/\/# sourceMappingURL=.*\s*$/, '\n'),
          map: sourceMapText!,
        }
      },
    },
  }
}

interface Node {
  type: string
  start: number
  end: number
}

/** The decorators in `program`, in source order. */
function findDecorators(program: object): { node: Node; isParameter: boolean }[] {
  const found: { node: Node; isParameter: boolean }[] = []
  const visit = (value: unknown, isParameter: boolean): void => {
    if (Array.isArray(value)) {
      for (const item of value) visit(item, isParameter)
      return
    }
    if (typeof value !== 'object' || value === null) return
    const node = value as Node
    if (node.type === 'Decorator') found.push({ node, isParameter })
    for (const [key, child] of Object.entries(node)) {
      // The type of a member or a variable has none.
      if (key === 'typeAnnotation') continue
      // `@Dec() private x = 1` is a property, an assignment and a name.
      const isPart = isParameter && ['decorators', 'parameter', 'left', 'argument'].includes(key)
      visit(child, key === 'params' || isPart)
    }
  }
  visit(program, false)
  return found
}
