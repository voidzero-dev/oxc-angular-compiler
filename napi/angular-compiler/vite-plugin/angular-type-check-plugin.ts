import { existsSync } from 'node:fs'
import { availableParallelism } from 'node:os'
import { dirname, join, normalize, relative, resolve } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'

import type { TypeCheckOptions, TypeCheckOutput, TypeCheckResult } from '#binding'
import type { ErrorPayload, Plugin, ResolvedConfig, ViteDevServer } from 'vite'

import { hasVitestPlugin } from './angular-server-plugin.js'
import { STAMP_FILE } from './angular-ssr-manifest-plugin.js'
import { isFileSystemCaseSensitive, pathKey } from './utils/case-sensitive.js'
import { codeFrame } from './utils/diagnostic.js'
import { directoryKey, fileKeys, fileStamp } from './utils/file-keys.js'
import { FileNames } from './utils/file-names.js'
import type { TemplateTransform } from './utils/transformed-type-check.js'
import type { TypeCheckProcess } from './utils/type-check-process.js'
import { CHECKED, SEARCH_INTERVAL, WatchedProject } from './utils/watched-project.js'

/** What to check, and the option of the plugin that no other process can call. */
export interface PluginTypeCheckOptions extends TypeCheckOptions {
  templateTransform?: TemplateTransform
}

/** A page asks for the type errors with this event, and the server tells them with it. */
const EVENT = 'angular:type-errors'
const CLIENT = '/@ng/type-errors'

/**
 * Vite has one overlay, which the last error wins and each update takes away. If the first update of
 * a page finds one, the page is reloaded. So the type errors have an element of their own, behind
 * that of Vite. Without the `base`, the page would load the client of Vite twice.
 */
const clientCode = (base: string) => `import { ErrorOverlay } from '${base}@vite/client'
const hot = import.meta.hot
class TypeErrors extends ErrorOverlay {
  constructor(error) {
    super(error)
    // Nothing shows that a long line goes on.
    this.shadowRoot.querySelector('.stack').style.cssText =
      'white-space: pre-wrap; overflow-wrap: anywhere'
  }
}
customElements.define('angular-type-errors', TypeErrors)
let known, overlay
hot.on('${EVENT}', (error) => {
  // Each check sends them, and the same ones again would flicker.
  const text = JSON.stringify(error)
  if (text === known) return
  known = text
  overlay?.close()
  overlay = error && new TypeErrors(error)
  if (overlay) document.body.prepend(overlay)
})
hot.send('${EVENT}')
`

const PLUGIN = '@oxc-angular/vite'

/** More than the 50 ms in which Vite's watcher tells of one change of a file only. */
const DELAY = 100

/**
 * How long no page loads anything until the first check in dev starts, in ms: together they would
 * take longer, and the page is what one waits for.
 */
const QUIET = 300
/** How long it waits for a page. One that is open looks for a restarted server each second. */
const PAGE_WAIT = 1000
/** The longest that it waits. A request can stay open, such as one for events of a proxied server. */
const MAX_PAGE_WAIT = 15_000

/** How many errors the overlay lists below the first one. */
const MAX_LISTED = 10

const SOURCE = /\.[cm]?[jt]sx?$/i

/** A check of builds that runs now or waits for its turn. */
interface RunningCheck {
  /** Its options. */
  key: string
  /** The builds that need its result. Without one, it ends or does not start. */
  builds: Set<object>
  /** Not set while it waits. */
  checker?: TypeCheckProcess
}
const running = new Map<Promise<TypeCheckResult>, RunningCheck>()

/** What a builder does, which builds its environments one after the other, or one build. */
interface Run {
  /** By their options. */
  checks: Map<string, Promise<TypeCheckResult>>
  /** The builds that have ended. One that starts again is part of another run. */
  ended: Set<object>
}
const runs = new WeakMap<object, Run>()
const builderOf = new WeakMap<object, object>()
/** Those of builds that failed. The files can be others when the next one starts. */
const outdated = new WeakSet<Promise<TypeCheckResult>>()
/** The results that a build has printed. */
const printed = new WeakSet<TypeCheckResult>()

/** The projects of builds that watch, by their options. */
const watched = new Map<string, WatchedProject>()

/** Reports type errors: in dev in the terminal and an overlay, and by failing a build. */
export function typeCheckPlugin(getOptions: () => PluginTypeCheckOptions): Plugin[] {
  // The build, if it has no environment (plain Rolldown).
  const self = {}
  const outputs = new Set<string>()
  let config: ResolvedConfig | undefined
  let server: ViteDevServer | undefined
  let page: PageLoad | undefined
  let dev: ReturnType<typeof checkInDev> | undefined
  let project: WatchedProject | undefined
  /** Whether the system tells of no changes. */
  let isPolling = false
  /** The check of each build. */
  const checks = new WeakMap<object, Promise<TypeCheckResult>>()

  const apply: Plugin['apply'] = ({ plugins }, { isPreview }) =>
    !isPreview && !hasVitestPlugin(plugins)

  const start: Plugin = {
    name: '@oxc-angular/vite-type-check-start',
    apply,
    buildStart: {
      // Before the plugins that generate sources here.
      order: 'pre',
      handler() {
        project?.begin(this.environment ?? self)
      },
    },
  }

  const check: Plugin = {
    name: '@oxc-angular/vite-type-check',
    apply,
    configResolved(resolved) {
      config = resolved
      for (const { build } of Object.values(resolved.environments)) {
        outputs.add(resolve(resolved.root, build.outDir))
      }
    },
    options(options) {
      const { watch } = options
      // Vite makes this of `build.watch.chokidar`, and ignores `build.watch.watcher`.
      if (watch) isPolling = watch.watcher?.usePolling === true
      if (!watch || !watch.include) return null
      // Rolldown would not tell of the files that start a round.
      return { ...options, watch: { ...watch, include: [watch.include, STAMP_FILE].flat() } }
    },
    outputOptions({ dir, file }) {
      outputs.add(dir ?? (file === undefined ? 'dist' : dirname(file)))
      return null
    },
    configureServer(started) {
      server = started
      page = new PageLoad(started)
    },
    buildApp: {
      order: 'pre',
      async handler(builder) {
        for (const environment of Object.values(builder.environments)) {
          builderOf.set(environment, builder)
        }
      },
    },
    buildStart: {
      // After the plugins that generate sources here.
      order: 'post',
      sequential: true,
      handler({ cwd, input }) {
        // The build of the app checks the code of its workers.
        if (config?.isWorker) return
        if (config?.command === 'serve') {
          // Not awaited, as the server listens after this hook.
          if (server) dev ??= checkInDev(server, getOptions(), page!)
          return
        }
        const build = this.environment ?? self
        let check: Promise<TypeCheckResult>
        if (this.meta.watchMode) {
          if (!project || project.isClosed) {
            const warn = (message: string) => this.warn(message)
            project = watchProject(getOptions(), build, isPolling, warn)
          }
          const directories = [...outputs].map((directory) => resolve(cwd, directory))
          const entries = Object.values(input).map((entry) => resolve(cwd, entry))
          check = project.start(build, directories, entries)
          const stamp = project.stampOf(build)
          if (stamp !== undefined) this.addWatchFile(stamp)
        } else {
          check = checkOnce(getOptions(), build)
        }
        checks.set(build, check)
        // Nobody waits for it if the build fails for another reason.
        check.catch(() => {})
      },
    },
    // The last hook before Vite empties the output directory.
    async buildEnd(error) {
      const build = this.environment ?? self
      const check = checks.get(build)
      if (!check) return
      // An error from here would replace that one.
      if (error) return giveUp(check, build)
      const options = getOptions()
      const outcome = await check.catch((crash: Error) => crash)
      const fail = (message: string) => {
        outdated.add(check)
        // tsdown empties its output before each build, so that a failed one leaves nothing there.
        if (this.meta.watchMode && !this.environment) return this.warn(message)
        // No other hook follows.
        project?.end(build)
        this.error({ message, stack: '' })
      }
      if (outcome instanceof Error) return fail(outcome.message)
      const problem = problemOf(outcome, options)
      if (problem) return fail(problem)
      const isKnown = printed.has(outcome)
      printed.add(outcome)
      // Of builds that run at once, tsdown shows the error of any one, unless they watch.
      const isElsewhere = isKnown && this.meta.watchMode
      const text = isElsewhere ? ' See the other build.' : `\n\n${outcome.text}`
      const message = summarize(outcome, options) + text
      if (outcome.errorCount > 0) fail(message)
      else if (outcome.warningCount > 0 && !isKnown) this.warn(message)
    },
    watchChange: {
      // Before the plugins that generate sources here.
      order: 'pre',
      handler(file, { event }) {
        if (dev) return dev.change(file, event)
        // All builds that watch mostly call this before one of them starts, and then get the same
        // result.
        project?.change(this.environment ?? self, file)
      },
    },
    closeWatcher() {
      if (!project) return
      project.leave(this.environment ?? self)
      if (!project.isClosed) return
      for (const [key, other] of watched) if (other === project) watched.delete(key)
    },
    writeBundle: {
      // After the plugins that generate sources here.
      order: 'post',
      sequential: true,
      handler() {
        // Not everybody who calls Rolldown closes the result.
        if (!this.environment) project?.end(self)
      },
    },
    closeBundle: {
      order: 'post',
      sequential: true,
      handler() {
        const build = this.environment ?? self
        project?.end(build)
        runs.get(builderOf.get(build) ?? build)?.ended.add(build)
        // If its check still runs, it failed before the `buildEnd` of this plugin.
        const check = checks.get(build)
        if (check && running.has(check)) giveUp(check, build)
        // A server closes its environments, and a restarted one starts another plugin.
        if (this.environment?.name === 'client') dev?.close()
      },
    },
    resolveId: {
      filter: { id: /^\/@ng\/type-errors$/ },
      handler: () => `\0${CLIENT}`,
    },
    load: {
      filter: { id: /^\0\/@ng\/type-errors$/ },
      handler: () => clientCode(config!.base),
    },
    transformIndexHtml: {
      // Before Vite, which adds the `base`.
      order: 'pre',
      handler: () =>
        server && hasOverlay(server)
          ? [{ tag: 'script', attrs: { type: 'module', src: CLIENT } }]
          : undefined,
    },
  }

  return [start, check]
}

function hasOverlay({ config }: ViteDevServer): boolean {
  const { hmr, ws } = config.server
  return ws !== false && hmr !== false && (typeof hmr !== 'object' || hmr.overlay !== false)
}

async function open(
  { templateTransform, ...options }: PluginTypeCheckOptions,
  output: TypeCheckOutput,
): Promise<TypeCheckProcess> {
  // Only loaded with the option. In JIT mode, no templates are checked.
  if (templateTransform && !options.jit) {
    const { TransformedTypeCheck } = await import('./utils/transformed-type-check.js')
    return new TransformedTypeCheck(options, output, templateTransform)
  }
  const { TypeCheckProcess } = await import('./utils/type-check-process.js')
  return new TypeCheckProcess(options, output)
}

/** The functions of a builder by their text, or a function of a build without one. */
const transforms = new WeakMap<object, Map<string, number>>()
let transformCount = 0

/**
 * The same for options that have the same result. Of functions, nobody knows that. But a builder
 * loads the config file again for each environment, and all have the same function then.
 */
function keyOf(options: PluginTypeCheckOptions, build: object): string {
  const { templateTransform } = options
  if (!templateTransform) return JSON.stringify(options)
  const owner = builderOf.get(build) ?? templateTransform
  const known = transforms.get(owner) ?? new Map<string, number>()
  transforms.set(owner, known)
  const text = String(templateTransform)
  if (!known.has(text)) known.set(text, transformCount++)
  return JSON.stringify([options, known.get(text)])
}

const BUILD_OUTPUT: TypeCheckOutput = { diagnostics: false, text: 'plain' }

/** One check for all environments of a builder, and for all builds that run at the same time. */
function checkOnce(options: PluginTypeCheckOptions, build: object): Promise<TypeCheckResult> {
  const key = keyOf(options, build)
  const builder = builderOf.get(build) ?? build
  let run = runs.get(builder)
  if (!run || run.ended.has(build)) {
    run = { checks: new Map(), ended: new Set() }
    runs.set(builder, run)
  }
  const others = [...running.keys()].filter((it) => running.get(it)!.key === key)
  let check = [run.checks.get(key), ...others].find((it) => it && !outdated.has(it))
  if (!check) {
    const state: RunningCheck = { key, builds: new Set() }
    const started = inTurn(async () => {
      const checker = (state.checker = await open(options, BUILD_OUTPUT))
      if (state.builds.size === 0) checker.close()
      return checker.check().finally(() => checker.close())
    })
    running.set(started, state)
    const end = () => running.delete(started)
    started.then(end, end)
    check = started
  }
  running.get(check)?.builds.add(build)
  run.checks.set(key, check)
  return check
}

/** `build` failed before it had the result of its check. */
function giveUp(check: Promise<TypeCheckResult>, build: object) {
  outdated.add(check)
  const state = running.get(check)
  state?.builds.delete(build)
  if (state?.builds.size === 0) state.checker?.close()
}

/** How many more checks may run: a workspace builds many packages at once, and each is a process. */
let free = Math.max(1, Math.floor(availableParallelism() / 2))
const waiting: (() => void)[] = []

async function inTurn<T>(run: () => Promise<T>): Promise<T> {
  if (free > 0) free--
  else await new Promise<void>((resolve) => waiting.push(resolve))
  try {
    return await run()
  } finally {
    const next = waiting.shift()
    if (next) next()
    else free++
  }
}

function watchProject(
  options: PluginTypeCheckOptions,
  build: object,
  isPolling: boolean,
  warn: (message: string) => void,
): WatchedProject {
  const key = keyOf(options, build)
  let project = watched.get(key)
  if (!project) {
    const describe = (outcome: TypeCheckResult | Error) =>
      outcome instanceof Error ? outcome.message : (problemOf(outcome, options) ?? outcome.text)
    project = new WatchedProject(
      resolve(options.tsconfig!),
      () => open(options, BUILD_OUTPUT),
      describe,
      isPolling,
      warn,
    )
    watched.set(key, project)
  }
  return project
}

/** Knows when the first page has loaded, from the requests to the server. */
class PageLoad {
  /** Settled then, or if there is no page. */
  readonly end: Promise<void>
  #requests = 0
  #isOver = false
  #settle!: () => void
  #quiet: NodeJS.Timeout | undefined
  #limit: NodeJS.Timeout | undefined

  constructor({ middlewares }: ViteDevServer) {
    this.end = new Promise((resolve) => (this.#settle = resolve))
    middlewares.use((_request, response, next) => {
      if (!this.#isOver) {
        this.#requests++
        clearTimeout(this.#quiet)
        response.once('close', () => {
          if (--this.#requests === 0) this.#waitFor(QUIET)
        })
      }
      next()
    })
  }

  /** The server starts. */
  start() {
    this.#limit = setTimeout(() => this.stop(), MAX_PAGE_WAIT)
    if (this.#requests === 0) this.#waitFor(PAGE_WAIT)
  }

  /** Does not wait any longer. */
  stop() {
    this.#isOver = true
    clearTimeout(this.#quiet)
    clearTimeout(this.#limit)
    this.#settle()
  }

  #waitFor(time: number) {
    if (this.#isOver) return
    clearTimeout(this.#quiet)
    this.#quiet = setTimeout(() => this.stop(), time)
  }
}

function checkInDev(server: ViteDevServer, options: PluginTypeCheckOptions, page: PageLoad) {
  const { config, watcher, environments } = server
  const { logger } = config
  const { hot } = environments.client
  const showsErrors = hasOverlay(server)
  const root = directoryKey(config.root)
  /** Whether the watcher follows a file, and not whatever is at its path. */
  const losesFiles = process.platform === 'linux' && !watcher.options.usePolling
  /** What changed since the last check started. */
  const changed = new Set<string>()
  /** The files of the last result, by key. Not set before the first one and after a crash. */
  let files: Set<string> | undefined
  /** The files that Vite's watcher only has from here, by {@link pathKey}. */
  const outside = new Set<string>()
  const names = new FileNames(() => !isFileSystemCaseSensitive(config.root))
  /** Those of them that were edited, with what they were like then, and what watches them again. */
  const edited = new Map<string, string | undefined>()
  let rewatch: NodeJS.Timeout | undefined
  /** Those of them that were deleted, with what they were like at the last look for them. */
  const deleted = new Map<string, string | undefined>()
  let search: NodeJS.Timeout | undefined
  let checker: TypeCheckProcess | undefined
  let last: Promise<TypeCheckResult> | undefined
  let timer: NodeJS.Timeout | undefined
  let isClosed = false
  let hadErrors = false
  /** Whether a file of the last result was edited since then. */
  let isEdited = false
  /** What was printed last. The first check says nothing if there is nothing to say. */
  let lastMessage = summarize({ errorCount: 0, warningCount: 0 }, options)
  /** What the overlay shows, or `null`. Not set while the next result is not there yet. */
  let shown: ErrorPayload['err'] | null | undefined

  if (showsErrors) {
    hot.on(EVENT, (_data, client) => {
      if (shown !== undefined) client.send(EVENT, shown)
    })
  }
  const text = process.stdout.hasColors?.() ? 'color' : 'plain'
  page.start()
  void page.end.then(async () => {
    if (isClosed) return
    const opened = await open(options, { diagnostics: showsErrors, text })
    if (isClosed) return
    checker = opened
    void check()
  })

  function checkSoon() {
    // Who edits has a page, or wants none.
    page.stop()
    shown = undefined
    timer ??= setTimeout(() => void check(), DELAY)
  }

  async function check() {
    if (!checker) return
    // The first check can come before that of a change, and has the change too.
    clearTimeout(timer)
    timer = undefined
    if (changed.size > 0) {
      const keyOf = fileKeys()
      // A new file outside of the root is not noticed. It can be what an import did not find.
      const isIncomplete = hadErrors || [...changed].some((file) => !keyOf(file).startsWith(root))
      checker.update({ changed: [...changed], isIncomplete })
      changed.clear()
    }
    const next = checker.check()
    // One that runs starts again for a change, and has its result.
    if (next === last) return
    last = next
    const outcome = await next.catch((crash: Error) => crash)
    if (isClosed) return
    files = outcome instanceof Error ? undefined : follow(outcome)
    // A file that nothing depended on before was edited after the check had started.
    const keyOf = fileKeys()
    if ([...changed].some((file) => files?.has(keyOf(file)))) checkSoon()
    // Another check follows.
    if (timer) return
    shown = report(outcome) ?? null
    if (showsErrors) hot.send(EVENT, shown)
  }

  /**
   * Checks again if a file is back: a library may delete its output first. Without it there can be
   * no error, as `skipLibCheck` hides those in the declarations of a library.
   */
  function findDeleted() {
    const start = performance.now()
    const found: string[] = []
    for (const [file, known] of deleted) {
      const stamp = fileStamp(file)
      if (stamp !== known) {
        deleted.set(file, stamp)
        changed.add(file)
        checkSoon()
        if (stamp === undefined) continue
        outside.add(pathKey(file))
        found.push(file)
      } else if (stamp !== undefined) {
        // The watcher has it: it would not if the file was away again when it was added.
        deleted.delete(file)
      }
    }
    // There can be thousands that never come back: this takes at most a hundredth of the time.
    const wait = Math.max(SEARCH_INTERVAL, 100 * (performance.now() - start))
    if (found.length > 0) {
      // It still has a file that was deleted twice in 100 ms, and would do nothing.
      watcher.unwatch(found)
      watcher.add(found)
    }
    search = deleted.size > 0 ? setTimeout(findDeleted, wait).unref() : undefined
  }

  /**
   * Watches the edited files again. `git checkout` deletes a file and writes it again at once: the
   * watcher tells of that, but goes on with the old file if the new one has the same inode number.
   */
  async function watchAgain() {
    const told = new Map(edited)
    edited.clear()
    // One that it ignores would never be there.
    const files = [...told.keys()].filter(isWatched())
    // In one call: each of them makes the watcher prepare what it ignores again.
    watcher.unwatch(files)
    let missing = files
    while (missing.length > 0) {
      watcher.add(missing)
      await sleep(DELAY, undefined, { ref: false })
      if (isClosed) return
      const isThere = isWatched()
      // One that did not exist for a moment is not watched.
      missing = missing.filter((file) => !isThere(file) && existsSync(file))
    }
    rewatch = edited.size > 0 ? setTimeout(watchAgain, DELAY).unref() : undefined
    // What nobody was told of, as the files were not watched.
    for (const file of files) {
      const stamp = fileStamp(file)
      if (stamp === (edited.get(file) ?? told.get(file))) continue
      watcher.emit(stamp === undefined ? 'unlink' : 'change', file)
    }
  }

  /** A function that says whether the watcher has a file now. */
  function isWatched(): (file: string) => boolean {
    const watched = Object.entries(watcher.getWatched()).flatMap(([directory, names]) =>
      names.map((name) => join(directory, name)),
    )
    const files = new Set(watched)
    return (file) => files.has(file)
  }

  /** The keys of the files of a result, all of which are watched from now on. */
  function follow(result: TypeCheckResult): Set<string> {
    const keyOf = fileKeys()
    const added: string[] = []
    const keys = result.files.map((file) => {
      const key = keyOf(file)
      // Vite watches its root. Of other files it only knows those that a page has loaded.
      if (!key.startsWith(root) && !outside.has(pathKey(file))) {
        outside.add(pathKey(file))
        // The watcher of macOS tells of a file by no other name. Others tell of it by the one that
        // they were given, and Vite can have added it by that.
        added.push(watcher.options.useFsEvents ? names.onDisk(file) : file)
      }
      return key
    })
    if (added.length > 0) watcher.add(added)
    return new Set(keys)
  }

  /** Prints what a check found and returns what the overlay shows. */
  function report(outcome: TypeCheckResult | Error): ErrorPayload['err'] | undefined {
    const problem = outcome instanceof Error ? outcome.message : problemOf(outcome, options)
    let message: string
    let text = ''
    let shown: ErrorPayload['err'] | undefined
    if (outcome instanceof Error || problem) {
      message = problem!
      shown = { plugin: PLUGIN, message, stack: '' }
      hadErrors = true
    } else {
      text = outcome.text && `\n\n${outcome.text}`
      message = summarize(outcome, options) + text
      shown = overlayOf(outcome, (file) => checker?.textOf(file))
      hadErrors = outcome.errorCount > 0
    }
    // With most edits Vite clears the terminal, so the errors are printed again, but not for each
    // file of a report that some tool writes. Why nothing was checked is mostly the same.
    if (message !== lastMessage || (text && isEdited)) {
      const type = hadErrors ? 'error' : text ? 'warn' : 'info'
      logger[type](`[${PLUGIN}] ${message}`, { timestamp: true })
    }
    lastMessage = message
    isEdited = false
    return shown
  }

  return {
    change(file: string, event: string) {
      if (isClosed) return
      changed.add(file)
      names.forgetDirectories()
      if (event === 'delete' && outside.delete(pathKey(file))) {
        // The watcher forgets it, and could only see it again in a directory that is still there.
        deleted.set(file, undefined)
        search ??= setTimeout(findDeleted, SEARCH_INTERVAL).unref()
      }
      const isOutside = outside.has(pathKey(file))
      if (losesFiles && isOutside && event === 'update') {
        edited.set(file, fileStamp(file))
        rewatch ??= setTimeout(watchAgain, DELAY).unref()
      }
      const isKnown = files?.has(fileKeys()(file)) ?? false
      isEdited ||= isKnown
      // Vite tells of all files in its root, such as a log.
      const isNews = event !== 'update' || !files
      // One outside can have been missing in the last check, and nothing says that it is back.
      if (isKnown || isOutside || (isNews && CHECKED.test(file))) checkSoon()
    },
    close() {
      isClosed = true
      page.stop()
      clearTimeout(timer)
      clearTimeout(search)
      clearTimeout(rewatch)
      checker?.close()
    },
  }
}

const plural = (count: number, name: string) => `${count} ${name}${count === 1 ? '' : 's'}`

type Counts = Pick<TypeCheckResult, 'errorCount' | 'warningCount'>

/** Names the tsconfig: the paths in the text start at its directory. */
function summarize({ errorCount, warningCount }: Counts, { tsconfig }: TypeCheckOptions): string {
  const errors = errorCount > 0 && plural(errorCount, 'error')
  const warnings = warningCount > 0 && plural(warningCount, 'warning')
  const counts = [errors, warnings].filter(Boolean).join(' and ') || 'no errors'
  return `Type checking ${relative(process.cwd(), tsconfig!)}: ${counts}.`
}

/** Why nothing was checked. There is no error if a tsconfig has `"files": []` and `references`. */
function problemOf(
  { errorCount, files }: TypeCheckResult,
  { tsconfig }: TypeCheckOptions,
): string | undefined {
  const exists = existsSync(tsconfig!)
  if (exists && (errorCount > 0 || files.some((file) => SOURCE.test(file)))) return undefined
  return (
    `Type checking: ${tsconfig} ${exists ? 'has no files' : 'does not exist'}. Set the ` +
    '`tsconfig` option to the tsconfig of the app, such as tsconfig.app.json.'
  )
}

/**
 * What Vite makes a link of. It loses the drive of `D:/a.ts:1:1`, and finds nothing in
 * `\\server\a.ts:1:1`.
 */
const linkOf = (file: string) => (/^[a-z]:/i.test(file) ? normalize(file) : file)

/** The first error, and the places of the others. `textOf` tells what a file is checked as. */
function overlayOf(
  { diagnostics }: TypeCheckResult,
  textOf: (file: string) => string | undefined,
): ErrorPayload['err'] | undefined {
  const [first, ...others] = diagnostics.filter((it) => it.category === 'error')
  if (!first) return undefined
  const placeOf = ({ location, relatedInformation }: typeof first) =>
    // A template that is no literal has the name of its class behind the file (`a.ts (A template)`).
    // What the error is related to is the place of the template then.
    [location, ...relatedInformation.map((it) => it.location)].find(
      (it) => it && existsSync(it.file),
    ) ?? location
  const list = others.slice(0, MAX_LISTED).map((error) => {
    const place = placeOf(error)
    // In a line of its own, as it can be long.
    const where = place ? `${linkOf(place.file)}:${place.line}:${place.column}\n    ` : ''
    return `${where}${error.code}: ${error.message.split('\n', 1)[0]}`
  })
  const unlisted = others.length - list.length
  if (unlisted > 0) list.push(`and ${unlisted} more, see the terminal`)
  const place = placeOf(first)
  return {
    plugin: PLUGIN,
    message: `${first.code}: ${first.message}`,
    loc: place && { file: linkOf(place.file), line: place.line, column: place.column },
    frame: codeFrame(place && { ...place, column: place.column - 1 }, place && textOf(place.file)),
    stack: list.length > 0 ? `${plural(others.length, 'other error')}:\n${list.join('\n')}` : '',
  }
}
