import { existsSync } from 'node:fs'
import { stat } from 'node:fs/promises'

import { normalizePath, type ViteDevServer } from 'vite'

import { readModifiedFile } from './read-file.js'

/** How long Vite's watcher (chokidar) reports no other change of a file after one. */
const WATCHER_THROTTLE_MS = 50

/** How long to wait for what the watcher may still report. */
const WATCHER_WAIT_MS = WATCHER_THROTTLE_MS + 10

/** An edit, the creation or the deletion of a file that Vite handed to the plugin. */
interface FileChange {
  /** When the file was as it is in `state`, as `performance.now()`. Until then, `Infinity`. */
  at: number
  /** The modules that were known to be compiled from the file: they are told of it. */
  readers: ReadonlySet<string>
  /** Whether they have been told. */
  isTold: boolean
  /** Whether `state` is the text of the file, or else what the file system says of it. */
  isText: boolean
  state: string | undefined
  /** Whether the file was still as in `state` after the watcher would have dropped a change. */
  isCompared: boolean
  /** Whether another module, that began to compile until then, is compiled from the file. */
  hasNewReader: boolean
  /** The modules that may have been compiled from what the file was before. */
  readonly missedBy: Set<string>
}

/** The compilation of some modules, which reads their files at any time while it runs. */
export interface Compilation {
  /** As `performance.now()`. */
  readonly startedAt: number
}

/** Some file events, each of them only once. */
export interface MissedEvents {
  /** The files that were edited, created or deleted. */
  files: string[]
  /**
   * The modules that may have been compiled from what the files were before, or failed to compile
   * while another file was created, which may be one that they need.
   */
  modules: Set<string>
}

/**
 * Finds the changes of files that no page is told of, which would keep what was made of the file
 * before them, or the error of a missing one:
 *
 * - Vite's watcher drops a change in the 50 ms after another one of the file: when an editor
 *   formats a file it saved, or when an error is undone. And it does not report a new file when it
 *   was told to watch it, as one of a component, just before it noticed, or may miss it while it
 *   reads the directory. These are reported through the watcher, so that Vite and all caches learn
 *   of them.
 * - The plugin tells about the modules that it knows to be compiled from the file. It learns that
 *   of a new one when that is compiled, which may have read the file before the change.
 * - It sends an update of a component, or tells about a file that is created, by what it knows
 *   then. A component may fail to compile after that, with what the files were before: a page that
 *   loads it has only the error, which an update does not help.
 *
 * Vite and the caches know of the last two. Only `tellMissed` is called for them, and once for each
 * change: when all that was being compiled at that time has ended. What begins later has it.
 */
export class FileChanges {
  /** The compilations that have not ended, the oldest one first. */
  readonly #running = new Set<Compilation>()
  /** The last change of each file, until nothing can have missed it any more. */
  readonly #changes = new Map<string, FileChange>()
  /** The same for the creations: any file may be the missing one, so only the last one counts. */
  #creation: { at: number; missedBy: Set<string> } | undefined
  /** The files (normalized) that were not there for a component. None that was reported since. */
  readonly #missing = new Set<string>()
  /** How often to look for them again. */
  #missingChecks = 0
  #isSettling = false
  readonly #readersOf: (file: string) => ReadonlySet<string>
  readonly #tellMissed: (missed: MissedEvents, server: ViteDevServer) => Promise<void>

  /** `readersOf` tells the modules that are now known to be compiled from a file. */
  constructor(
    readersOf: (file: string) => ReadonlySet<string>,
    tellMissed: (missed: MissedEvents, server: ViteDevServer) => Promise<void>,
  ) {
    this.#readersOf = readersOf
    this.#tellMissed = tellMissed
  }

  /** To be called before Vite starts to listen to the watcher of `server`. */
  watch({ watcher }: ViteDevServer): void {
    // What Vite will hand to the plugin.
    watcher.prependListener('change', (file) => this.#changes.delete(normalizePath(file)))
    watcher.prependListener('add', (file) => this.#missing.delete(normalizePath(file)))
  }

  /**
   * Vite hands over that `file` was edited, created or deleted. To be called before anything is
   * compiled with it. Returns what to call when the modules have been told of it that are known to
   * be compiled from the file.
   *
   * `isText`: whether to compare the text of the file. That is not read (it may be a large asset)
   * if nothing is known to be compiled from it.
   */
  async add(file: string, isText: boolean, server: ViteDevServer): Promise<() => void> {
    const change: FileChange = {
      at: Infinity,
      readers: this.#readersOf(file),
      isTold: false,
      isText,
      state: undefined,
      isCompared: false,
      hasNewReader: false,
      missedBy: new Set(),
    }
    this.#changes.set(file, change)
    change.state = await stateOf(file, isText)
    change.at = performance.now()
    return () => {
      change.isTold = true
      this.#settleAfter(change.at + WATCHER_WAIT_MS - performance.now(), server)
    }
  }

  /** Vite hands over that a file was created. */
  addCreated(): void {
    // What has failed until now is told of it. And what is compiled from now on has it.
    this.#creation =
      this.#running.size > 0 ? { at: performance.now(), missedBy: new Set() } : undefined
  }

  /** `file`, which components are compiled from, does not exist. */
  addMissing(file: string): void {
    this.#missing.add(normalizePath(file))
  }

  /** Something starts to be compiled. To be handed to `end`, whatever happens. */
  start(): Compilation {
    const compilation = { startedAt: performance.now() }
    this.#running.add(compilation)
    return compilation
  }

  /**
   * `compilation` has ended, and the files that `modules` are compiled from are known.
   * `hasFailed`: a page shows their error.
   */
  end(
    compilation: Compilation,
    modules: Iterable<string>,
    hasFailed: boolean,
    server: ViteDevServer,
  ): void {
    this.#running.delete(compilation)
    // A component that has the file makes the watcher watch it, which may not report it then.
    const isThere = () =>
      [...this.#missing].some((file) => {
        const readers = this.#readersOf(file)
        return [...modules].some((module) => readers.has(module))
      })
    if (hasFailed || isThere()) this.#checkMissing(server)
    if (this.#changes.size === 0 && !this.#creation) return
    const { startedAt } = compilation
    for (const [file, change] of this.#changes) {
      const isEarlier = startedAt <= change.at
      // The watcher drops nothing after that.
      if (startedAt > change.at + WATCHER_THROTTLE_MS) continue
      const readers = this.#readersOf(file)
      for (const module of modules) {
        if (change.readers.has(module) && !(isEarlier && hasFailed)) continue
        if (!readers.has(module) && !(hasFailed && file === normalizePath(module))) continue
        change.hasNewReader = true
        if (isEarlier) change.missedBy.add(module)
      }
    }
    if (hasFailed && this.#creation && startedAt <= this.#creation.at) {
      for (const module of modules) this.#creation.missedBy.add(module)
    }
    if (this.#isSettling) return
    this.#isSettling = true
    // After the caller has recorded the failure.
    this.#settleAfter(0, server)
  }

  /**
   * Reports the missing files that are there now if the watcher does not. Looks for them twice: it
   * may just have been told to watch one.
   */
  #checkMissing(server: ViteDevServer): void {
    const isChecking = this.#missingChecks > 0
    this.#missingChecks = 2
    if (isChecking) return
    const check = () => {
      const found = [...this.#missing].filter((file) => existsSync(file))
      const report = () => {
        // Not one that was reported meanwhile.
        for (const file of found) if (this.#missing.delete(file)) server.watcher.emit('add', file)
        if (--this.#missingChecks > 0) check()
      }
      setTimeout(report, WATCHER_WAIT_MS).unref?.()
    }
    check()
  }

  #settleAfter(ms: number, server: ViteDevServer): void {
    const settle = () => {
      this.#isSettling = false
      this.#settle(server).catch((error: unknown) => {
        server.config.logger.error(String(error), { timestamp: true })
      })
    }
    setTimeout(settle, Math.max(0, ms)).unref?.()
  }

  /** Tells what was missed of the events that nothing can miss any more. */
  async #settle(server: ViteDevServer): Promise<void> {
    const [oldest] = this.#running
    const hasEnded = (at: number) => !oldest || oldest.startedAt > at
    const missed: MissedEvents = { files: [], modules: new Set() }
    if (this.#creation && hasEnded(this.#creation.at)) {
      missed.modules = this.#creation.missedBy
      this.#creation = undefined
    }

    const now = performance.now()
    const settleChange = async (file: string, change: FileChange) => {
      if (!change.isCompared && (change.isText || change.hasNewReader)) {
        const state = await stateOf(file, change.isText)
        // The watcher reported another one meanwhile.
        if (this.#changes.get(file) !== change) return
        if (state !== change.state && state !== undefined) {
          if (change.state !== undefined || change.missedBy.size > 0) {
            server.watcher.emit('change', file)
            return
          }
        }
        change.isCompared = true
      }
      if (change.missedBy.size > 0 && hasEnded(change.at)) {
        // The watcher reports when it is deleted after that.
        if (change.state === undefined || existsSync(file)) {
          missed.files.push(file)
          for (const module of change.missedBy) missed.modules.add(module)
        }
        change.missedBy.clear()
      }
      if (hasEnded(change.at + WATCHER_THROTTLE_MS)) this.#changes.delete(file)
    }
    const isDropped = ({ at }: FileChange) => now > at + WATCHER_THROTTLE_MS
    await Promise.all(
      [...this.#changes]
        .filter(([, change]) => change.isTold && isDropped(change))
        .map(([file, change]) => settleChange(file, change)),
    )
    if (missed.modules.size > 0) await this.#tellMissed(missed, server)
  }
}

/** What is another one after `file` was written. Nothing for a file that cannot be read. */
function stateOf(file: string, isText: boolean): Promise<string | undefined> {
  const state = isText
    ? readModifiedFile(file)
    : stat(file).then(({ mtimeMs, ctimeMs, size }) => `${mtimeMs} ${ctimeMs} ${size}`)
  return state.catch(() => undefined)
}
