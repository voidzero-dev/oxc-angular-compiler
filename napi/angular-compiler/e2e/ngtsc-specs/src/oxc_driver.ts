/**
 * Replaces upstream's `ngp_test_driver.ts`: answers the same calls with `oxc_angular_compiler`.
 *
 * TypeScript does here what it does in a project built with Oxc: it type checks the sources as
 * written, emits their declarations, and removes the types from Oxc's output. Everything Angular
 * comes from Oxc.
 */
import { writeFileSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'

import {
  compileComponentHmrUpdateSync,
  injectDtsDeclarations,
  transformAngularFileSync,
  type OxcError,
  type TransformOptions,
  type TransformResult,
} from '@oxc-angular/vite/api'
import ts from 'typescript'

import { angularOptionErrors } from '../../../vite-plugin/utils/angular-options.ts'
import { composeSourceMaps, type RawSourceMap } from './compose_source_maps.ts'
import { DiskCopy } from './disk_copy.ts'
import {
  CopiedCode,
  printAddedDeclarations,
  printGenerated,
  rebuildGeneratedCode,
} from './print.ts'
import {
  AdapterResourceLoader,
  defaultGatherDiagnostics,
  exitCodeFromResult,
  getRootDirs,
  ngErrorCode,
  NgtscTestCompilerHost,
  type AbsoluteFsPath,
  type CompilerOptions,
  type CustomTransformers,
  type FileSystem,
  type MockFileSystem,
  type Program,
} from './upstream.ts'
import { ANGULAR_VERSION, parseVersion, PLACEHOLDER_VERSION } from './versions.ts'

export function isNgpTestMode(): boolean {
  return process.env.NG_COMPILER_BACKEND === 'oxc'
}

export function toPosixPath(path: string): string {
  return path
}

/** Oxc compiles every file from scratch, so there is nothing to carry from build to build. */
export class NgpCompilationSession {
  recordChangedFile(): void {}
  dispose(): void {}
}

/** Maps `angularCompilerOptions` like the Vite plugin maps its own options. */
function toTransformOptions(
  options: CompilerOptions,
  rootDirs: string[],
  file: string,
  tsconfigPath: string,
): TransformOptions {
  const coreVersion = options['_angularCoreVersion'] as string | undefined
  // In local mode ngtsc cannot look into other files, so Oxc must not either.
  const isLocal = options.compilationMode === 'experimental-local'
  return {
    // Also tells `CopiedCode` what Oxc generated.
    sourcemap: true,
    angularVersion: parseVersion(
      coreVersion === undefined || coreVersion === PLACEHOLDER_VERSION
        ? ANGULAR_VERSION
        : coreVersion,
    ),
    compilationMode: options.compilationMode === 'partial' ? 'partial' : 'full',
    crossFileElision: !isLocal,
    resolveImportedValues: !isLocal,
    baseDir: dirname(file),
    compileNonExportedClasses: options['compileNonExportedClasses'] !== false,
    rootDirs,
    tsconfigPath,
    emitClassMetadata: options['supportTestBed'] !== false,
    enableI18nLegacyMessageIdFormat: options.enableI18nLegacyMessageIdFormat !== false,
    enableTemplateSourceLocations: options.enableTemplateSourceLocations,
    forbidOrphanComponents: options.forbidOrphanComponents,
    hmr: options['_enableHmr'] === true,
    i18NUseExternalIds: options.i18nUseExternalIds !== false,
    i18nPreserveWhitespaceForLegacyExtraction: options.i18nPreserveWhitespaceForLegacyExtraction,
    i18nNormalizeLineEndingsInICUs: options.i18nNormalizeLineEndingsInICUs,
    externalRuntimeStyles: options['externalRuntimeStyles'] === true,
    onlyExplicitDeferDependencyImports: options.onlyExplicitDeferDependencyImports,
    legacyOptionalChaining: options.legacyOptionalChaining,
    preserveWhitespaces: options.preserveWhitespaces,
    strictInjectionParameters: options.strictInjectionParameters,
    strictStandalone: options.strictStandalone,
    strictTemplates: options.strictTemplates,
    fullTemplateTypeCheck: options.fullTemplateTypeCheck,
    declaration: options.declaration,
  }
}

/** What the message of a COMPONENT_RESOURCE_NOT_FOUND error (NG2008) names. */
const MISSING_RESOURCE = /^Could not find (template|stylesheet) file '(.+)'/

/**
 * Where the text that ngtsc chains to a message starts. Oxc has it in one string: after a space for
 * VALUE_HAS_WRONG_TYPE (NG1010), whose chained text is always one of three sentences, and after a
 * line break for INITIALIZER_API_DISALLOWED_MEMBER_VISIBILITY (NG1053).
 */
const CHAINED_TEXT: Record<string, RegExp> = {
  NG1010: / (?=Value (?:is of type '|is a reference to '|could not be determined statically\.))/,
  NG1053: /\n/,
}

/**
 * The errors whose advice ngtsc has as related information, at a class. Oxc gives it as advice for
 * a class of another file, as its labels are places in the compiled one.
 */
const RELATED_IN_OTHER_FILE = new Set(['NG6002', 'NG6003'])

interface OxcCompilation {
  source: ts.SourceFile
  result: TransformResult
  /** The files of the resources the source refers to, by URL. */
  resources: Map<string, string>
}

class OxcProgram {
  readonly compilations = new Map<string, OxcCompilation>()
  private readonly disk: DiskCopy
  private readonly loader: AdapterResourceLoader
  private readonly rootDirs: string[]
  private readonly tsconfigPath: string

  constructor(
    fs: FileSystem,
    readonly tsProgram: ts.Program,
    private readonly host: ts.CompilerHost,
    private readonly options: CompilerOptions,
    tsconfigPath: string,
  ) {
    const rootDirs = getRootDirs(host, options)
    this.disk = new DiskCopy(fs as MockFileSystem)
    this.rootDirs = rootDirs.map((dir: string) => this.disk.toDisk(dir))
    this.tsconfigPath = this.disk.toDisk(tsconfigPath)
    // The build tool reads the resources, so where they are found is not Oxc's doing.
    this.loader = new AdapterResourceLoader(
      Object.assign(Object.create(host), { rootDirs }) as ConstructorParameters<
        typeof AdapterResourceLoader
      >[0],
      options,
    )
    if (fs.exists(tsconfigPath as AbsoluteFsPath)) {
      this.moveRootDirs(fs.readFile(tsconfigPath as AbsoluteFsPath))
    } else {
      this.writeTsconfig()
    }
  }

  /** Points the absolute `rootDirs` of the spec's tsconfig.json, which is `text`, to the copy. */
  private moveRootDirs(text: string): void {
    const { config } = ts.parseConfigFileTextToJson(this.tsconfigPath, text)
    const rootDirs: string[] | undefined = config?.compilerOptions?.rootDirs
    if (!rootDirs?.some((dir) => dir.startsWith('/'))) return
    config.compilerOptions.rootDirs = rootDirs.map((dir) =>
      dir.startsWith('/') ? this.disk.toDisk(dir) : dir,
    )
    writeFileSync(this.tsconfigPath, JSON.stringify(config))
  }

  /** The compliance suites have no tsconfig.json; this is what theirs would say. */
  private writeTsconfig(): void {
    const { baseUrl, emitDecoratorMetadata, importHelpers, lib, paths, rootDirs, target } =
      this.options
    const config = {
      compilerOptions: {
        ...(baseUrl !== undefined && { baseUrl: this.disk.toDisk(baseUrl) }),
        ...(rootDirs && { rootDirs: rootDirs.map((dir: string) => this.disk.toDisk(dir)) }),
        ...(target !== undefined && { target: ts.ScriptTarget[target] }),
        ...(lib && { lib: lib.map((file: string) => file.replace(/^lib\.|\.d\.ts$/g, '')) }),
        emitDecoratorMetadata,
        experimentalDecorators: true,
        importHelpers,
        paths,
      },
    }
    writeFileSync(this.tsconfigPath, JSON.stringify(config))
  }

  /** Files ngtsc would emit. */
  sources(): ts.SourceFile[] {
    return this.tsProgram
      .getSourceFiles()
      .filter(
        (file) => !file.isDeclarationFile && !this.tsProgram.isSourceFileFromExternalLibrary(file),
      )
  }

  /** Calls `compile` again with the resources it reports missing, as long as there are some. */
  private withResources<T extends { errors: OxcError[]; missingLinkUrls?: string[] }>(
    file: string,
    found: Map<string, string>,
    compile: (resources: {
      templates: Record<string, string>
      styles: Record<string, string[]>
    }) => T,
    missingUrls: (result: T) => { templates: string[]; styles: string[] },
  ): T {
    const resources = { templates: {}, styles: {} } as {
      templates: Record<string, string>
      styles: Record<string, string[]>
    }
    const read = (url: string): string | undefined => {
      try {
        const path = this.loader.resolve(url, file)
        const content = this.loader.load(path)
        found.set(url, path)
        return content
      } catch {
        return undefined
      }
    }
    for (;;) {
      const result = compile(resources)
      const missing = missingUrls(result)
      let foundSome = false
      for (const url of missing.templates) {
        const content = url in resources.templates ? undefined : read(url)
        if (content === undefined) continue
        resources.templates[url] = content
        foundSome = true
      }
      for (const url of missing.styles) {
        const content = url in resources.styles ? undefined : read(url)
        if (content === undefined) continue
        resources.styles[url] = [content]
        foundSome = true
      }
      if (!foundSome) return result
    }
  }

  compile(): void {
    for (const source of this.sources()) {
      if (!/\.[cm]?tsx?$/.test(source.fileName)) continue
      const file = this.disk.toDisk(source.fileName)
      const options = toTransformOptions(this.options, this.rootDirs, file, this.tsconfigPath)
      const resources = new Map<string, string>()
      const result = this.withResources(
        source.fileName,
        resources,
        (found) => transformAngularFileSync(source.text, file, options, found as never),
        ({ errors, missingLinkUrls }) => {
          const missing = { templates: [] as string[], styles: [...missingLinkUrls] }
          for (const { code, message } of errors) {
            const match = code?.name === 'NG2008' ? MISSING_RESOURCE.exec(message) : null
            if (match) missing[match[1] === 'template' ? 'templates' : 'styles'].push(match[2])
          }
          return missing
        },
      )
      this.compilations.set(source.fileName, { source, result, resources })
    }
  }

  hmrUpdate(fileName: string, className: string): string | null {
    // The binding leaves it to its caller to ask only when HMR is on.
    if (this.options['_enableHmr'] !== true) return null
    const source = this.tsProgram.getSourceFile(fileName)!
    const file = this.disk.toDisk(source.fileName)
    const options = toTransformOptions(this.options, this.rootDirs, file, this.tsconfigPath)
    const result = this.withResources(
      source.fileName,
      new Map(),
      (found) =>
        compileComponentHmrUpdateSync(source.text, file, className, options, found as never, {}),
      ({ missingTemplateUrl, missingStyleUrls }) => ({
        templates: missingTemplateUrl == null ? [] : [missingTemplateUrl],
        styles: missingStyleUrls,
      }),
    )
    return result.hmrModule === ''
      ? null
      : printGenerated(this.fromDisk(result.hmrModule), source.fileName)
  }

  /** Oxc is given paths on disk; anything it prints has to name the mock file system's. */
  private fromDisk(code: string): string {
    return code.replaceAll(this.disk.root, '').replaceAll(encodeURIComponent(this.disk.root), '')
  }

  diagnostics(): ts.Diagnostic[] {
    return [...this.compilations.values()].flatMap(({ source, result, resources }) =>
      [...result.errors, ...result.warnings].map((error) =>
        this.toDiagnostic(error, source, resources),
      ),
    )
  }

  private toDiagnostic(
    error: OxcError,
    source: ts.SourceFile,
    resources: Map<string, string>,
  ): ts.Diagnostic {
    let file: ts.SourceFile | undefined
    let start: number | undefined
    let length: number | undefined
    const [label, ...related] = error.labels
    const spanOf = ({ start, end }: { start: number; end: number }) => ({
      start,
      length: end - start,
    })
    // `file:line:column`, the position ngc prints. It is the only one for external templates.
    const position = /^(.+):(\d+):(\d+)$/.exec(error.helpMessage ?? '')
    if (label !== undefined) {
      file = source
      ;({ start, length } = spanOf(label))
    } else if (position !== null) {
      const url = position[1]
      const path = resources.get(url) ?? this.disk.fromDisk(url)
      file =
        path === source.fileName
          ? source
          : ts.createSourceFile(path, this.host.readFile(path) ?? '', ts.ScriptTarget.Latest)
      start = file.getPositionOfLineAndCharacter(Number(position[2]) - 1, Number(position[3]) - 1)
      length = 0
    }
    const category =
      error.severity === 'Error'
        ? ts.DiagnosticCategory.Error
        : error.severity === 'Warning'
          ? ts.DiagnosticCategory.Warning
          : ts.DiagnosticCategory.Message
    // Errors that only Oxc has, about other files for example, have no code.
    const name = error.code?.name ?? ''
    const code = name === '' ? 0 : ngErrorCode(Number(name.slice('NG'.length)))
    const message = this.fromDisk(error.message)
    const help = error.helpMessage === null ? null : this.fromDisk(error.helpMessage)
    const chainedAt = CHAINED_TEXT[name]?.exec(message)
    const messageText = message.slice(0, chainedAt?.index)
    // ngtsc puts its advice in a chained message too, and other places in related information.
    const advice =
      chainedAt != null ? message.slice(chainedAt.index + 1) : position === null ? help : null
    const isElsewhere = RELATED_IN_OTHER_FILE.has(name) && advice != null
    return {
      source: 'ngtsc',
      category,
      code,
      messageText:
        advice == null || isElsewhere
          ? messageText
          : {
              messageText,
              category,
              code,
              next: [{ messageText: advice, category: ts.DiagnosticCategory.Message, code: 0 }],
            },
      file,
      start,
      length,
      ...(isElsewhere && {
        relatedInformation: [
          {
            category: ts.DiagnosticCategory.Message,
            code: 0,
            file: undefined,
            start: undefined,
            length: undefined,
            messageText: advice,
          },
        ],
      }),
      ...(related.length > 0 && {
        relatedInformation: related.map((span) => ({
          category: ts.DiagnosticCategory.Message,
          code: 0,
          messageText: span.message ?? '',
          file: source,
          ...spanOf(span),
        })),
      }),
    }
  }

  emit(
    writeFile: ts.WriteFileCallback,
    customTransformers: CustomTransformers | undefined,
  ): ts.Diagnostic[] {
    const diagnostics: ts.Diagnostic[] = []
    let overlay: ts.Program | undefined
    for (const source of this.sources()) {
      if (!this.options.emitDeclarationOnly) {
        const compilation = this.compilations.get(source.fileName)
        const code =
          compilation === undefined ? source.text : this.fromDisk(compilation.result.code)
        const output = ts.createSourceFile(source.fileName, code, this.options.target!, true)
        const needsTypes =
          this.options.rootDir === undefined ||
          this.options.outDir === undefined ||
          (this.options.emitDecoratorMetadata === true && hasDecorators(output))
        const program = needsTypes
          ? (overlay ??= this.createOverlayProgram())
          : createSingleFileProgram(output, this.options)
        this.emitJavaScript(program, source, compilation, writeFile, customTransformers)
      }
      if (this.options.declaration) {
        diagnostics.push(...this.emitDeclarations(source, writeFile))
      }
    }
    return diagnostics
  }

  /** The program with Oxc's output in place of the sources. */
  private createOverlayProgram(): ts.Program {
    const host: ts.CompilerHost = Object.create(this.host)
    host.getSourceFile = (fileName, languageVersion, ...rest) => {
      const compilation = this.compilations.get(fileName)
      return compilation === undefined
        ? this.host.getSourceFile(fileName, languageVersion, ...rest)
        : ts.createSourceFile(
            fileName,
            this.fromDisk(compilation.result.code),
            languageVersion,
            true,
          )
    }
    const options: ts.CompilerOptions = { ...this.options, ...LOWERING_OPTIONS }
    return ts.createProgram(this.tsProgram.getRootFileNames(), options, host)
  }

  private emitJavaScript(
    program: ts.Program,
    source: ts.SourceFile,
    compilation: OxcCompilation | undefined,
    writeFile: ts.WriteFileCallback,
    customTransformers: CustomTransformers | undefined,
  ): void {
    const { sourceMap, inlineSourceMap } = this.options
    const before: ts.TransformerFactory<ts.SourceFile>[] = []
    const file = program.getSourceFile(source.fileName)!
    const map: RawSourceMap | undefined =
      compilation?.result.map == null ? undefined : JSON.parse(compilation.result.map)
    if (map !== undefined) {
      before.push(
        rebuildGeneratedCode(
          source,
          new CopiedCode(source, file, map.mappings),
          Boolean(sourceMap || inlineSourceMap),
        ),
      )
    }
    program.emit(
      file,
      (fileName, text, ...rest) => {
        const path = resolve('/', fileName)
        if (map !== undefined && path.endsWith('.map')) {
          text = JSON.stringify(this.composeMap(JSON.parse(text), map, path, compilation!))
        } else if (map !== undefined && inlineSourceMap) {
          text = text.replace(INLINE_SOURCE_MAP, (_, prefix: string, data: string) => {
            const outer = JSON.parse(Buffer.from(data, 'base64').toString())
            const composed = JSON.stringify(this.composeMap(outer, map, path, compilation!))
            return prefix + Buffer.from(composed).toString('base64')
          })
        }
        writeFile(path, text, ...rest)
      },
      undefined,
      false,
      {
        before: [...before, ...(customTransformers?.beforeTs ?? [])],
        after: customTransformers?.afterTs,
      },
    )
  }

  private composeMap(
    outer: RawSourceMap,
    inner: RawSourceMap,
    mapPath: string,
    { source, resources }: OxcCompilation,
  ): RawSourceMap {
    // Oxc names a template after where its URL leads from the source. Its caller reads the file,
    // so only that knows when it was in another root directory.
    const templates = new Map(
      [...resources].map(([url, path]) => [resolve(dirname(source.fileName), url), path]),
    )
    return composeSourceMaps(
      outer,
      inner,
      inner.sources.map((innerSource) => {
        const path = resolve('/', this.disk.fromDisk(innerSource))
        return relative(join(dirname(mapPath), outer.sourceRoot ?? ''), templates.get(path) ?? path)
      }),
    )
  }

  private emitDeclarations(
    source: ts.SourceFile,
    writeFile: ts.WriteFileCallback,
  ): readonly ts.Diagnostic[] {
    const declarations = this.compilations.get(source.fileName)?.result.dtsDeclarations ?? []
    const { diagnostics } = this.tsProgram.emit(
      source,
      (fileName, text, ...rest) => {
        const path = resolve('/', fileName)
        if (declarations.length > 0 && path.endsWith('.d.ts')) {
          text = printAddedDeclarations(
            injectDtsDeclarations(
              text,
              declarations.map((declaration) => ({ ...declaration, sourceFile: source.fileName })),
            ),
            path,
          )
        }
        writeFile(path, text, ...rest)
      },
      undefined,
      /* emitOnlyDtsFiles */ true,
    )
    return diagnostics
  }

  dispose(): void {
    this.disk.remove()
  }
}

const INLINE_SOURCE_MAP = /(\/\/# sourceMappingURL=data:application\/json;base64,)([\w+/=]+)/

/** Leaves nothing but the types to TypeScript: Oxc decides which imports stay. */
const LOWERING_OPTIONS: ts.CompilerOptions = {
  verbatimModuleSyntax: true,
  noCheck: true,
  noEmitOnError: false,
  declaration: false,
  composite: false,
}

function hasDecorators(node: ts.Node): boolean {
  return (
    ts.isDecorator(node) ||
    ts.forEachChild(node, (child) => hasDecorators(child) || undefined) === true
  )
}

/** Like `ts.transpileModule`, but with the output paths of a program. */
function createSingleFileProgram(file: ts.SourceFile, options: ts.CompilerOptions): ts.Program {
  return ts.createProgram(
    [file.fileName],
    {
      ...options,
      ...LOWERING_OPTIONS,
      isolatedModules: true,
      noResolve: true,
      noLib: true,
      lib: undefined,
      types: [],
      paths: undefined,
      rootDirs: undefined,
    },
    {
      fileExists: (name) => name === file.fileName,
      readFile: () => undefined,
      getSourceFile: (name) => (name === file.fileName ? file : undefined),
      getDefaultLibFileName: () => 'lib.d.ts',
      writeFile: () => {},
      getCurrentDirectory: () => '/',
      getCanonicalFileName: (name) => name,
      useCaseSensitiveFileNames: () => true,
      getNewLine: () => (options.newLine === ts.NewLineKind.CarriageReturnLineFeed ? '\r\n' : '\n'),
    },
  )
}

function unsupported(feature: string): never {
  throw new Error(`oxc_angular_compiler has no ${feature}`)
}

/** Compiles a program the way `performCompilation` does, stopping at the same errors. */
export function performNgpCompilationSync(params: {
  fs: FileSystem
  basePath: AbsoluteFsPath
  tsconfigPath: AbsoluteFsPath
  rootNames: readonly string[]
  options: CompilerOptions
  emit: boolean
  customTransformers?: CustomTransformers
  writeFileCallback?: ts.WriteFileCallback
}) {
  const { fs, tsconfigPath, rootNames, options, emit } = params
  const host = new NgtscTestCompilerHost(fs, options)
  const tsProgram = ts.createProgram({ rootNames, options, host })
  const program = new OxcProgram(fs, tsProgram, host, options, tsconfigPath)
  const isLocal = options.compilationMode === 'experimental-local'

  const forEachFile = (
    get: (file: ts.SourceFile) => readonly ts.Diagnostic[],
  ): readonly ts.Diagnostic[] => tsProgram.getSourceFiles().flatMap(get)
  const diagnostics = [
    ...defaultGatherDiagnostics({
      getTsOptionDiagnostics: () => tsProgram.getOptionsDiagnostics(),
      getNgOptionDiagnostics: () =>
        angularOptionErrors(options).map(({ code, message }) => ({
          source: 'angular',
          category: ts.DiagnosticCategory.Error,
          code: code === undefined ? 0 : ngErrorCode(Number(code.slice('NG'.length))),
          messageText: message,
          file: undefined,
          start: undefined,
          length: undefined,
        })),
      getTsSyntacticDiagnostics: () =>
        forEachFile((file) => tsProgram.getSyntacticDiagnostics(file)),
      getTsSemanticDiagnostics: () =>
        isLocal ? [] : forEachFile((file) => tsProgram.getSemanticDiagnostics(file)),
      getNgStructuralDiagnostics: () => [],
      getNgSemanticDiagnostics: () => {
        program.compile()
        return program.diagnostics()
      },
    } satisfies Partial<Program> as unknown as Program),
  ]

  const emittedFiles: AbsoluteFsPath[] = []
  if (emit && exitCodeFromResult(diagnostics) === 0) {
    const writeFile = params.writeFileCallback ?? host.writeFile.bind(host)
    diagnostics.push(
      ...program.emit((fileName, ...rest) => {
        const path = fs.resolve(fileName)
        // TypeScript writes a source map before its file, but lists it after.
        const isMapped = emittedFiles.at(-1) === `${path}.map`
        emittedFiles.splice(isMapped ? -1 : emittedFiles.length, 0, path)
        writeFile(fileName, ...rest)
      }, params.customTransformers),
    )
  }
  if (emit) program.dispose()

  return {
    exitCode: exitCodeFromResult(diagnostics),
    diagnostics,
    tsProgram,
    emittedFiles,
    preprocessedTsMap: new Map(
      [...program.compilations].map(([file, { result }]) => [file, result.code]),
    ),
    compiler: {
      emitHmrUpdateModuleSync: (file: string, className: string) =>
        program.hmrUpdate(file, className),
      getIndexedComponentsSync: () => unsupported('component indexer'),
      analyzer: { close: () => program.dispose() },
    },
  }
}
