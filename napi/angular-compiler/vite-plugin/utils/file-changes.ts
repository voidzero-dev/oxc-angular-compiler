import { stat } from 'node:fs/promises'

import type { ViteDevServer } from 'vite'

import { readModifiedFile } from './read-file.js'

/** How long Vite's watcher (chokidar) reports no other change of a file after one. */
const WATCHER_THROTTLE_MS = 50

/** A change of a file that Vite handed to the plugin. */
interface FileChange {
  /** When the file was as it is in `state`, as `performance.now()`. */
  at: number
  /** The modules that were known to be compiled from the file. */
  readers: readonly string[]
  /** Whether `state` is the text of the file, or else what the file system says of it. */
  isText: boolean
  state: string | undefined
}

/**
 * Finds the changes of files that no page is told of, which would keep what was made of the file
 * before them:
 *
 * - Vite's watcher drops a change in the 50 ms after another one of the file: when an editor
 *   formats a file it saved, or when an error is undone.
 * - The plugin tells about the modules that it knows to be compiled from the file. It learns that
 *   of a new one when that is compiled, which may have read the file before the change.
 *
 * They are reported through the watcher, so that Vite and all caches learn of them.
 */
export class FileChanges {
  /** The last one of each file, if the watcher reported no other one since. */
  readonly #changes = new Map<string, FileChange>()
  /** The files whose last change is reported again, and since when they are as they are. */
  readonly #repeated = new Map<string, number>()
  readonly #readersOf: (file: string) => Set<string>

  /** `readersOf` tells the modules that are now known to be compiled from a file. */
  constructor(readersOf: (file: string) => Set<string>) {
    this.#readersOf = readersOf
  }

  /** The watcher reports a change of `file` (normalized), which Vite will hand to the plugin. */
  forget(file: string): void {
    this.#changes.delete(file)
    this.#repeated.delete(file)
  }

  /**
   * Vite hands over a change of `file`. To be called before anything is compiled with it, and
   * `reportDropped` after that. `isText`: whether to compare the text of the file. That is not
   * read (it may be a large asset) if nothing is known to be compiled from it.
   */
  async add(file: string, readers: readonly string[], isText: boolean): Promise<void> {
    const at = this.#repeated.get(file)
    const change: FileChange = { at: at ?? performance.now(), readers, isText, state: undefined }
    this.#changes.set(file, change)
    change.state = await stateOf(file, isText)
    if (at === undefined) change.at = performance.now()
  }

  /** Reports a change of `file` that the watcher dropped after the last one. */
  reportDropped(file: string, server: ViteDevServer): void {
    const change = this.#changes.get(file)
    if (change?.isText) this.#check(file, change, server, change.at)
  }

  /**
   * `reader` was compiled, which began at `startedAt`, and is known now to be compiled from its
   * files. Reports a change of one of them that it may not have, and was not told of.
   */
  addReader(reader: string, startedAt: number, server: ViteDevServer): void {
    for (const [file, change] of this.#changes) {
      // The watcher drops nothing after that.
      if (startedAt > change.at + WATCHER_THROTTLE_MS) continue
      if (change.readers.includes(reader) || !this.#readersOf(file).has(reader)) continue
      const isMissed = startedAt <= change.at
      // For those that are compiled at the same time together.
      if (isMissed) this.#check(file, change, server, performance.now(), true)
      // `reportDropped` compares a text.
      else if (!change.isText) this.#check(file, change, server, change.at)
    }
  }

  /**
   * Once the watcher drops no change any more that comes after `since`: reports one of `file` if
   * it is not as it was at `change`, or if a module has missed that.
   */
  #check(
    file: string,
    change: FileChange,
    server: ViteDevServer,
    since: number,
    isMissed = false,
  ): void {
    const isLast = () => this.#changes.get(file) === change
    const check = async () => {
      if (!isLast()) return
      const state = await stateOf(file, change.isText)
      // The watcher reports when it is deleted.
      if (!isLast() || state === undefined) return
      const isSame = state === change.state
      if (!isMissed && (isSame || change.state === undefined)) return
      this.forget(file)
      server.watcher.emit('change', file)
      // What is compiled since then has it, and does not miss this one.
      if (isSame) this.#repeated.set(file, change.at)
    }
    const wait = since + WATCHER_THROTTLE_MS + 10 - performance.now()
    setTimeout(() => void check(), Math.max(0, wait)).unref?.()
  }
}

/** What is another one after `file` was written. Nothing for a file that cannot be read. */
function stateOf(file: string, isText: boolean): Promise<string | undefined> {
  const state = isText
    ? readModifiedFile(file)
    : stat(file).then(({ mtimeMs, ctimeMs, size }) => `${mtimeMs} ${ctimeMs} ${size}`)
  return state.catch(() => undefined)
}
