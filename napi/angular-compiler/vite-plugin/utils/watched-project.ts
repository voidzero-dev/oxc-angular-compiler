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

/** How long to wait for a round before asking for it again, at first. */
const PATIENCE = 1000

/** What a new or deleted file is like that a check can depend on: a source, template, style, JSON. */
export const CHECKED =
  /\.(?:[cm]?[jt]sx?|html?|svg|css|s[ac]ss|less|styl(?:us)?|p(?:ost)?css|sss|json)$/i

/** What a build writes that a check can depend on. */
const OUTPUT = /\.(?:d\.[cm]?ts|[cm]?js)$/i

/** Directories without sources, some of which tools write to all the time. */
const IGNORED = /^(?:node_modules|\.(?:angular|git|hg|nx|svn))$/

type Outcome = TypeCheckResult | Error

/**
 * The project of builds that watch, which have one process.
 *
 * Rolldown starts a round for each change of a file that it is told to watch. A plugin that writes
 * types in each round would start the next one with that. On Linux, Rolldown also loses a file that
 * is deleted, even if it is there again. So it is told of none that only the check reads. This
 * follows them, checks again when one changes, and starts a round if the result is another one.
 */
export class WatchedProject {
  readonly checker: Promise<TypeCheckProcess>
  /** The output directories of each of the builds. */
  readonly builds = new Map<object, string[]>()
  /** The tsconfig and the entries of the builds, which can be in an output directory too. */
  readonly sources: Set<string>
  /** A file that the builds watch: a change of it starts a round. */
  readonly stamp: string | undefined
  readonly #directory: string
  readonly #describe: (outcome: Outcome) => string
  #watcher: { close(): void } | undefined
  #isClosed = false
  /** The check of the last round. */
  #last: Promise<TypeCheckResult> | undefined
  /** The last result, and the keys of its files. */
  #result: TypeCheckResult | undefined
  #files = new Set<string>()
  /** What changed since the last check, but for what Rolldown has told of. */
  readonly #changed = new Set<string>()
  #isIncomplete = false
  #timer: NodeJS.Timeout | undefined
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
    this.sources = new Set([tsconfig])
    this.#directory = dirname(tsconfig)
    this.#describe = describe
    try {
      this.stamp = createStampFile()
    } catch (error) {
      warn(
        'could not make a temporary file, so an edit of a file with only types starts no build: ' +
          String(error),
      )
    }
    this.checker = open().then(async (checker) => {
      // Before the first check, so that nothing is missed that changes while it runs.
      if (!isPolling) await this.#watch(warn)
      return checker
    })
  }

  /** Checks for a round. If nothing changed since the last check, it is that one. */
  check(): Promise<TypeCheckResult> {
    clearTimeout(this.#request)
    this.#last = this.checker.then((checker) => this.#check(checker))
    return this.#last
  }

  /** Rolldown has told of a change, and starts a round with it. */
  async change(file: string): Promise<void> {
    if (this.stamp !== undefined && pathKey(file) === pathKey(this.stamp)) return
    clearTimeout(this.#timer)
    this.#timer = undefined
    this.#changed.clear()
    this.#told.set(pathKey(file), fileStamp(file))
    const checker = await this.checker
    checker.update({ isIncomplete: true })
  }

  close(): void {
    this.#isClosed = true
    clearTimeout(this.#timer)
    clearTimeout(this.#search)
    clearTimeout(this.#request)
    void this.checker.then((checker) => {
      this.#watcher?.close()
      checker.close()
    })
  }

  async #watch(warn: (message: string) => void) {
    // Only loaded with the option.
    const { watchFiles } = await import('../type-check/watch-files.js')
    this.#watcher = watchFiles(
      this.#directory,
      (name) => IGNORED.test(name),
      (file) => this.#add(file),
      () => {
        this.#isIncomplete = true
        this.#checkSoon()
      },
      {
        onError: (error) => warn(`${error}. Looking for file changes every few seconds.`),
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
    this.#checkSoon()
  }

  #checkSoon() {
    if (!this.#isClosed) this.#timer ??= setTimeout(() => void this.#checkAgain(), DELAY).unref()
  }

  async #checkAgain() {
    this.#timer = undefined
    const keyOf = fileKeys()
    const isWritten = this.#outputs(keyOf)
    // Not a log, for example.
    const isChecked = (file: string) => CHECKED.test(file) || this.#files.has(keyOf(file))
    const changed = [...this.#changed].filter((file) => isChecked(file) && !isWritten(file))
    const isIncomplete = this.#isIncomplete
    this.#changed.clear()
    this.#isIncomplete = false
    if (changed.length === 0 && !isIncomplete) return
    const checker = await this.checker
    checker.update({ changed, isIncomplete })
    const outcome = await outcomeOf(this.#check(checker))
    // A round that has started since then can have the same one.
    const last = await outcomeOf(this.#last!)
    if (!this.#isClosed && this.#describe(outcome) !== this.#describe(last)) this.#startRound()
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
    const own = Array.from(this.sources, keyOf)
    const outputs = [...this.builds.values()].flat().map(directoryKey)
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
   * Asks for a round until there is one: Rolldown begins to watch the stamp at the end of the first
   * one, and on macOS it misses what changes while it begins to watch other files.
   */
  #startRound(patience = PATIENCE) {
    clearTimeout(this.#request)
    if (this.stamp === undefined) return
    try {
      writeFileSync(this.stamp, `${performance.now()}`)
    } catch {
      // Something has emptied the directory for temporary files.
    }
    this.#request = setTimeout(() => this.#startRound(2 * patience), patience).unref()
  }
}

const outcomeOf = (check: Promise<TypeCheckResult>): Promise<Outcome> =>
  check.catch((crash: Error) => crash)
