import { watch, writeFileSync } from 'node:fs'
import { dirname } from 'node:path'

import type { TypeCheckResult } from '#binding'

import { createStampFile } from '../angular-ssr-manifest-plugin.js'
import { pathKey } from './case-sensitive.js'
import { directoryKey, fileKeys, fileStamp } from './file-keys.js'
import type { TypeCheckProcess } from './type-check-process.js'

/** How long to wait for more changes, and until Rolldown has told of one that it has seen too. */
const DELAY = 100

/** How long to wait at least between two looks at files that nothing tells of. */
export const SEARCH_INTERVAL = 300

/** How long to wait for rounds before asking for them again, at first. */
const PATIENCE = 1000

/** How long to wait for a round to begin after Rolldown has told of a change. */
const START = 1000

/** How many rounds in a row are asked for at once. */
const MAX_ROUNDS = 3

/** How long to wait at most before the next one. */
const MAX_WAIT = 10_000

/** What a new or deleted file is like that a check can depend on: a source, template, style, JSON. */
export const CHECKED =
  /\.(?:[cm]?[jt]sx?|html?|svg|css|s[ac]ss|less|styl(?:us)?|p(?:ost)?css|sss|json)$/i

/** What a build writes that a check can depend on. */
const OUTPUT = /\.(?:d\.[cm]?ts|[cm]?js)$/i

/** Directories without sources, some of which tools write to all the time. */
const IGNORED = /^(?:node_modules|\.(?:angular|git|hg|nx|svn))$/

type Outcome = TypeCheckResult | Error

interface WatchedBuild {
  /** Its output directories. */
  outputs: string[]
  /** A file that only this build watches: a change of it starts a round. */
  stamp: string | undefined
  /** Whether Rolldown has told it of a change, and mostly starts a round with that. */
  isTold: boolean
  /** Whether that round has begun, so that it goes on to {@link isRunning} or ends. */
  hasBegun: boolean
  /** Whether a round runs that has checked. */
  isRunning: boolean
  /** What its last round says of the check, once that is done. */
  last?: string
}

/**
 * The project of builds that watch, which have one process.
 *
 * Rolldown starts a round for each change of a file that it is told to watch. A plugin that writes
 * types in each round would start the next one with that. On Linux, Rolldown also loses a file that
 * is deleted, even if it is there again. So it is told of none that only the check reads. This
 * follows them, checks again when one changes, and starts a round of each build whose last one had
 * another result. The edit of a file that only one build has can fix the others too.
 *
 * All of this waits for the end of a round: a plugin may delete its types in there before it writes
 * them again. If a plugin starts a program that does so and does not wait for it, each round can lead
 * to the next one, so these come later and later.
 */
export class WatchedProject {
  readonly #checker: Promise<TypeCheckProcess>
  readonly #builds = new Map<object, WatchedBuild>()
  /** The tsconfig and the entries of the builds, which can be in an output directory too. */
  readonly #sources: Set<string>
  readonly #directory: string
  readonly #describe: (outcome: Outcome) => string
  readonly #warn: (message: string) => void
  #watcher: { close(): void } | undefined
  #isClosed = false
  /** The last result, and the keys of its files. */
  #result: TypeCheckResult | undefined
  #files = new Set<string>()
  /** What changed since the last check. */
  readonly #changed = new Set<string>()
  /** Whether something did that is not in there. */
  #isIncomplete = false
  #timer: NodeJS.Timeout | undefined
  #isComparing = false
  /** What the files that Rolldown has told of were like then, by {@link pathKey}. */
  readonly #told = new Map<string, string | undefined>()
  /**
   * The files that a result depended on and that nothing tells of, such as those outside of the
   * directory, with what they were like at the last look.
   */
  readonly #others = new Map<string, string | undefined>()
  /** Those that were another one then. */
  readonly #changing = new Set<string>()
  #search: NodeJS.Timeout | undefined
  #request: NodeJS.Timeout | undefined
  #patience = PATIENCE
  /** How many rounds in a row this has asked for. */
  #rounds = 0
  /** When the last round has ended. */
  #ended = 0
  /** Runs out if no round starts after Rolldown has told of a change. */
  #expected: NodeJS.Timeout | undefined

  /**
   * @param tsconfig its absolute path
   * @param open starts the type checker
   * @param describe what a build says of a check
   * @param isPolling whether the system tells of no changes
   * @param warn is called if something cannot be watched
   */
  constructor(
    tsconfig: string,
    open: () => Promise<TypeCheckProcess>,
    describe: (outcome: Outcome) => string,
    isPolling: boolean,
    warn: (message: string) => void,
  ) {
    this.#sources = new Set([tsconfig])
    this.#directory = dirname(tsconfig)
    this.#describe = describe
    this.#warn = warn
    this.#checker = open().then(async (checker) => {
      // Before the first check, so that nothing is missed that changes while it runs.
      if (!isPolling) await this.#watch()
      return checker
    })
  }

  get isClosed(): boolean {
    return this.#isClosed
  }

  /**
   * Checks for a round of `build` that starts, with its output directories and its entries. If
   * nothing changed since the last check, it is that one.
   */
  start(build: object, outputs: string[], entries: string[]): Promise<TypeCheckResult> {
    this.#stopTimers()
    this.#patience = PATIENCE
    for (const entry of entries) this.#sources.add(entry)
    const { stamp } = this.#builds.get(build) ?? { stamp: this.#createStamp() }
    const state: WatchedBuild = { outputs, stamp, isTold: false, hasBegun: false, isRunning: true }
    this.#builds.set(build, state)
    const check = this.#checker.then((checker) => {
      this.#update(checker)
      return this.#check(checker)
    })
    void outcomeOf(check).then((outcome) => (state.last = this.#describe(outcome)))
    return check
  }

  /** What `build` has to watch, once it has started. */
  stampOf(build: object): string | undefined {
    return this.#builds.get(build)?.stamp
  }

  /** A round of `build` begins. Other plugins may write files before {@link start}. */
  begin(build: object): void {
    const state = this.#builds.get(build)
    if (state) state.hasBegun = true
  }

  /** Rolldown has told `build` of a change, and mostly starts a round with it. */
  change(build: object, file: string): void {
    const state = this.#builds.get(build)
    if (!state) return
    this.#stopTimers()
    state.isTold = true
    // Also for the stamp: other plugins may write files before the check.
    this.#isIncomplete = true
    const key = pathKey(file)
    this.#told.set(key, fileStamp(file))
    const isStamp = ({ stamp }: WatchedBuild) => stamp !== undefined && pathKey(stamp) === key
    if (![...this.#builds.values()].some(isStamp)) this.#rounds = 0
    this.#expectRounds()
  }

  /**
   * The round of `build` has ended. Nobody tells it if another plugin fails after the check: all
   * waits for the next round then.
   */
  end(build: object): void {
    const state = this.#builds.get(build)
    if (!state) return
    state.hasBegun = false
    if (state.isRunning) {
      state.isRunning = false
    } else if (state.isTold) {
      // Another plugin has failed before the check, and would do so again.
      state.isTold = false
      state.last = undefined
    }
    this.#ended = performance.now()
    this.#expectRounds()
    this.#compareSoon()
  }

  /** `build` does not watch any more. Without another one, this is closed. */
  leave(build: object): void {
    this.#builds.delete(build)
    if (this.#builds.size > 0) return this.#compareSoon()
    this.#isClosed = true
    this.#stopTimers()
    clearTimeout(this.#search)
    clearTimeout(this.#expected)
    void this.#checker.then((checker) => {
      this.#watcher?.close()
      checker.close()
    })
  }

  #createStamp(): string | undefined {
    try {
      return createStampFile()
    } catch (error) {
      this.#warn(
        'could not make a temporary file, so an edit of a file with only types starts no build: ' +
          String(error),
      )
      return undefined
    }
  }

  /**
   * Rolldown tells all builds of `rolldown.watch([a, b])` of a change, and starts a round only of those
   * that have the file.
   */
  #expectRounds() {
    clearTimeout(this.#expected)
    this.#expected = setTimeout(() => {
      const builds = [...this.#builds.values()]
      // Its end calls this again.
      if (builds.some(({ hasBegun, isRunning }) => hasBegun || isRunning)) return
      for (const build of builds) build.isTold = false
      this.#compareSoon()
    }, START).unref()
  }

  #stopTimers() {
    clearTimeout(this.#timer)
    clearTimeout(this.#request)
    this.#timer = undefined
  }

  async #watch() {
    // Only loaded with the option.
    const { watchFiles } = await import('../type-check/watch-files.js')
    this.#watcher = watchFiles(
      this.#directory,
      (name) => IGNORED.test(name),
      (file) => this.#add(file),
      () => {
        this.#isIncomplete = true
        this.#compareSoon()
      },
      {
        onError: (error) => this.#warn(`${error}. Looking for file changes every few seconds.`),
        // The process ends with the watcher of Rolldown.
        watch: (directory, options, listener) =>
          watch(directory, { ...options, persistent: false }, listener),
      },
    )
  }

  /** `file` has changed, or was added or removed. */
  #add(file: string) {
    const key = pathKey(file)
    if (this.#told.has(key) && this.#told.get(key) === fileStamp(file)) return
    this.#changed.add(file)
    // An edit, and not what the last round has led to.
    if (performance.now() - this.#ended > MAX_WAIT) this.#rounds = 0
    this.#compareSoon()
  }

  get #isBusy(): boolean {
    const builds = [...this.#builds.values()]
    return builds.some(({ isTold, hasBegun, isRunning }) => isTold || hasBegun || isRunning)
  }

  #compareSoon() {
    if (this.#isClosed || this.#isBusy) return
    const wait = Math.min(DELAY * 2 ** Math.max(0, this.#rounds - MAX_ROUNDS + 1), MAX_WAIT)
    this.#timer ??= setTimeout(() => void this.#compare(), wait).unref()
  }

  /** Checks again if something changed, and starts a round of each build that says something else. */
  async #compare(isAgain = false) {
    this.#stopTimers()
    // If it could not start, the round has failed with that.
    const checker = await this.#checker.catch(() => undefined)
    if (!checker) return
    this.#update(checker)
    // The check of another call goes on until it has this change too.
    if (this.#isComparing) return
    this.#isComparing = true
    const outcome = await outcomeOf(this.#check(checker))
    this.#isComparing = false
    // After a round, this is called again.
    if (this.#isClosed || this.#isBusy) return
    const text = this.#describe(outcome)
    const isOther = ({ last }: WatchedBuild) => last !== undefined && last !== text
    const others = [...this.#builds.values()].filter(isOther)
    const stamps = others.flatMap(({ stamp }) => stamp ?? [])
    if (stamps.length > 0 && !isAgain) this.#rounds++
    this.#startRounds(stamps)
  }

  /** Tells the type checker what changed since the last check. */
  #update(checker: TypeCheckProcess) {
    if (this.#changed.size === 0 && !this.#isIncomplete) return
    const keyOf = fileKeys()
    const isWritten = this.#outputs(keyOf)
    // Not a log, for example.
    const isChecked = (file: string) => CHECKED.test(file) || this.#files.has(keyOf(file))
    const changed = [...this.#changed].filter((file) => isChecked(file) && !isWritten(file))
    const isIncomplete = this.#isIncomplete
    this.#changed.clear()
    this.#isIncomplete = false
    if (changed.length > 0 || isIncomplete) checker.update({ changed, isIncomplete })
  }

  async #check(checker: TypeCheckProcess): Promise<TypeCheckResult> {
    const result = await checker.check()
    if (!this.#isClosed && result !== this.#result) this.#follow(result)
    return result
  }

  #follow(result: TypeCheckResult) {
    const keyOf = fileKeys()
    this.#result = result
    this.#files = new Set(result.files.map(keyOf))
    const isWritten = this.#outputs(keyOf)
    const directory = directoryKey(this.#directory)
    for (const file of result.files) {
      if (this.#others.has(file)) continue
      const key = keyOf(file)
      const names = key.startsWith(directory) ? key.slice(directory.length).split(/[\\/]/) : []
      const isWatched = this.#watcher && names.length > 0 && !names.some((it) => IGNORED.test(it))
      if (!isWatched && !isWritten(file)) this.#others.set(file, fileStamp(file))
    }
    if (this.#others.size > 0) this.#search ??= setTimeout(this.#look, SEARCH_INTERVAL).unref()
  }

  /**
   * A function that tells what the builds write: that would start them again and again. `keyOf` is
   * one of {@link fileKeys}.
   */
  #outputs(keyOf: (file: string) => string): (file: string) => boolean {
    const own = Array.from(this.#sources, keyOf)
    const outputs = [...this.#builds.values()].flatMap((build) => build.outputs).map(directoryKey)
    // Those that have sources in them too, as if the output directory is that of the project.
    const mixed = new Set(outputs.filter((output) => own.some((key) => key.startsWith(output))))
    return (file) => {
      const key = keyOf(file)
      const isWritten = (output: string) => !mixed.has(output) || OUTPUT.test(key)
      return outputs.some((output) => key.startsWith(output) && isWritten(output))
    }
  }

  /** Looks at the files that nothing tells of. */
  readonly #look = () => {
    const start = performance.now()
    let isQuiet = true
    for (const [file, known] of this.#others) {
      const stamp = fileStamp(file)
      if (stamp === known) continue
      this.#others.set(file, stamp)
      this.#changing.add(file)
      isQuiet = false
    }
    // All at once, if a library deletes its output and is built again.
    if (isQuiet) {
      for (const file of this.#changing) this.#add(file)
      this.#changing.clear()
    }
    // There can be thousands: this takes at most a hundredth of the time.
    const wait = Math.max(SEARCH_INTERVAL, 100 * (performance.now() - start))
    this.#search = setTimeout(this.#look, wait).unref()
  }

  /**
   * Asks for rounds until they are there: Rolldown begins to watch a stamp at the end of the first
   * one, and on macOS it misses what changes while it begins to watch other files.
   */
  #startRounds(stamps: string[]) {
    if (stamps.length === 0) return
    for (const stamp of stamps) {
      try {
        writeFileSync(stamp, `${performance.now()}`)
      } catch {
        // Something has emptied the directory for temporary files.
      }
    }
    this.#request = setTimeout(() => void this.#compare(true), this.#patience).unref()
    this.#patience *= 2
  }
}

const outcomeOf = (check: Promise<TypeCheckResult>): Promise<Outcome> =>
  check.catch((crash: Error) => crash)
